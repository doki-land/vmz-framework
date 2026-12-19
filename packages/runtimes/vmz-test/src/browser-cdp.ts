/**
 * In-tree Chrome DevTools Protocol (CDP) browser transport for the VMZ Browser Host.
 *
 * It replaces the third-party `puppeteer-core` package with the small subset the
 * host actually consumes: launching or attaching to Chrome, opening a page,
 * navigating, evaluating JS, console/exception/network-failure events, and
 * screenshot/DOM evidence. It speaks CDP over a minimal RFC 6455 WebSocket
 * client implemented on `node:net` / `node:tls`, so no external dependency and
 * no built-in `WebSocket` global are required.
 */

import { spawn, type ChildProcess } from 'node:child_process';
import crypto from 'node:crypto';
import http from 'node:http';
import net from 'node:net';
import tls from 'node:tls';
import fs from 'node:fs';

type EventHandler = (...args: any[]) => void;

interface PendingRequest {
    method: string;
    resolve: (value: any) => void;
    reject: (error: Error) => void;
}

/** Minimal RFC 6455 client: text frames, ping/pong, close, fragmented messages. */
class MiniWebSocket {
    private socket: net.Socket | null = null;
    private buffer: Buffer = Buffer.alloc(0);
    private fragments: Buffer[] = [];
    private closed = false;
    onmessage: ((data: string) => void) | null = null;
    onclose: (() => void) | null = null;
    onerror: ((error: Error) => void) | null = null;

    static connect(endpoint: string): Promise<MiniWebSocket> {
        const client = new MiniWebSocket();
        return client.open(endpoint).then(() => client);
    }

    private open(endpoint: string): Promise<void> {
        const url = new URL(endpoint);
        if (url.protocol !== 'ws:' && url.protocol !== 'wss:') {
            return Promise.reject(new Error(`unsupported WebSocket protocol: ${endpoint}`));
        }
        const host = url.hostname;
        const port = Number(url.port || (url.protocol === 'wss:' ? 443 : 80));
        const path = `${url.pathname || '/'}${url.search || ''}`;
        const key = crypto.randomBytes(16).toString('base64');
        const secure = url.protocol === 'wss:';
        return new Promise((resolve, reject) => {
            let settled = false;
            let upgraded = false;
            let handshake = Buffer.alloc(0);
            const socket = secure ? tls.connect({ host, port, servername: host }) : net.connect({ host, port });
            this.socket = socket;
            socket.setNoDelay(true);
            const fail = (error: Error): void => {
                if (!settled) {
                    settled = true;
                    reject(error);
                }
                this.onerror?.(error);
            };
            socket.on('error', fail);
            socket.on('close', () => {
                this.closed = true;
                this.onclose?.();
                if (!settled) fail(new Error('WebSocket closed before handshake completed'));
            });
            socket.on(secure ? 'secureConnect' : 'connect', () => {
                socket.write(
                    `GET ${path} HTTP/1.1\r\n` +
                        `Host: ${host}:${port}\r\n` +
                        `Upgrade: websocket\r\n` +
                        `Connection: Upgrade\r\n` +
                        `Sec-WebSocket-Key: ${key}\r\n` +
                        `Sec-WebSocket-Version: 13\r\n` +
                        '\r\n',
                );
            });
            socket.on('data', (chunk: Buffer) => {
                if (!upgraded) {
                    handshake = Buffer.concat([handshake, chunk]);
                    const headerEnd = handshake.indexOf('\r\n\r\n');
                    if (headerEnd < 0) return;
                    const headerText = handshake.subarray(0, headerEnd).toString('latin1');
                    if (!/^HTTP\/1\.1 101\b/.test(headerText)) {
                        fail(new Error(`WebSocket upgrade rejected: ${headerText.split('\r\n')[0]}`));
                        socket.destroy();
                        return;
                    }
                    upgraded = true;
                    if (!settled) {
                        settled = true;
                        resolve();
                    }
                    const rest = handshake.subarray(headerEnd + 4);
                    if (rest.length > 0) this.consume(rest);
                    return;
                }
                this.consume(chunk);
            });
        });
    }

    private consume(chunk: Buffer): void {
        this.buffer = this.buffer.length === 0 ? Buffer.from(chunk) : Buffer.concat([this.buffer, chunk]);
        for (;;) {
            if (this.buffer.length < 2) return;
            const first = this.buffer[0];
            const second = this.buffer[1];
            const fin = (first & 0x80) !== 0;
            const opcode = first & 0x0f;
            const masked = (second & 0x80) !== 0;
            let length = second & 0x7f;
            let offset = 2;
            if (length === 126) {
                if (this.buffer.length < offset + 2) return;
                length = this.buffer.readUInt16BE(offset);
                offset += 2;
            } else if (length === 127) {
                if (this.buffer.length < offset + 8) return;
                const high = this.buffer.readUInt32BE(offset);
                const low = this.buffer.readUInt32BE(offset + 4);
                length = high * 0x100000000 + low;
                offset += 8;
            }
            let maskKey: Buffer | null = null;
            if (masked) {
                if (this.buffer.length < offset + 4) return;
                maskKey = this.buffer.subarray(offset, offset + 4);
                offset += 4;
            }
            if (this.buffer.length < offset + length) return;
            const payload = Buffer.from(this.buffer.subarray(offset, offset + length));
            if (maskKey) {
                const key = maskKey;
                for (let index = 0; index < payload.length; index++) {
                    payload[index] = payload[index]! ^ key[index % 4]!;
                }
            }
            this.buffer = this.buffer.subarray(offset + length);
            this.handleFrame(fin, opcode, payload);
        }
    }

    private handleFrame(fin: boolean, opcode: number, payload: Buffer): void {
        if (opcode === 0x8) {
            this.close();
            return;
        }
        if (opcode === 0x9) {
            this.sendFrame(0xa, payload);
            return;
        }
        if (opcode === 0xa) return;
        if (opcode === 0x1 || opcode === 0x2 || opcode === 0x0) {
            if (opcode !== 0x0) this.fragments = [payload];
            else this.fragments.push(payload);
            if (fin) {
                const complete = Buffer.concat(this.fragments);
                this.fragments = [];
                this.onmessage?.(complete.toString('utf8'));
            }
        }
    }

    private sendFrame(opcode: number, payload: Buffer): void {
        const socket = this.socket;
        if (!socket || this.closed || socket.destroyed) return;
        const length = payload.length;
        let header: Buffer;
        if (length < 126) {
            header = Buffer.alloc(2);
            header[0] = 0x80 | opcode;
            header[1] = 0x80 | length;
        } else if (length < 65536) {
            header = Buffer.alloc(4);
            header[0] = 0x80 | opcode;
            header[1] = 0x80 | 126;
            header.writeUInt16BE(length, 2);
        } else {
            header = Buffer.alloc(10);
            header[0] = 0x80 | opcode;
            header[1] = 0x80 | 127;
            header.writeUInt32BE(Math.floor(length / 0x100000000), 2);
            header.writeUInt32BE(length >>> 0, 6);
        }
        const mask = crypto.randomBytes(4);
        const masked = Buffer.alloc(length);
        for (let index = 0; index < length; index++) {
            masked[index] = payload[index]! ^ mask[index % 4]!;
        }
        socket.write(Buffer.concat([header, mask, masked]));
    }

    send(text: string): void {
        this.sendFrame(0x1, Buffer.from(text, 'utf8'));
    }

    close(): void {
        if (this.closed) return;
        this.closed = true;
        try {
            this.sendFrame(0x8, Buffer.alloc(0));
        } catch {
            /* ignore */
        }
        try {
            this.socket?.end();
        } catch {
            /* ignore */
        }
        this.onclose?.();
    }
}

/** Multiplexed CDP connection with request ids and flattened session events. */
class CdpConnection {
    private socket: MiniWebSocket;
    private nextId = 1;
    private pending = new Map<number, PendingRequest>();
    private listeners = new Set<(message: any) => void>();
    private closed = false;

    private constructor(socket: MiniWebSocket) {
        this.socket = socket;
        socket.onmessage = (data) => this.onMessage(data);
        socket.onclose = () => this.onClosed();
        socket.onerror = () => {};
    }

    static async open(endpoint: string): Promise<CdpConnection> {
        const socket = await MiniWebSocket.connect(endpoint);
        return new CdpConnection(socket);
    }

    send(method: string, params: any = {}, sessionId?: string): Promise<any> {
        if (this.closed) return Promise.reject(new Error('CDP connection closed'));
        const id = this.nextId++;
        const message: any = { id, method, params };
        if (sessionId) message.sessionId = sessionId;
        return new Promise((resolve, reject) => {
            this.pending.set(id, { method, resolve, reject });
            try {
                this.socket.send(JSON.stringify(message));
            } catch (error) {
                this.pending.delete(id);
                reject(error instanceof Error ? error : new Error(String(error)));
            }
        });
    }

    onEvent(listener: (message: any) => void): () => void {
        this.listeners.add(listener);
        return () => this.listeners.delete(listener);
    }

    private onMessage(raw: string): void {
        let message: any;
        try {
            message = JSON.parse(raw);
        } catch {
            return;
        }
        if (message && message.id !== undefined) {
            const pending = this.pending.get(message.id);
            if (!pending) return;
            this.pending.delete(message.id);
            if (message.error) {
                const detail = message.error.message || 'CDP error';
                pending.reject(
                    new Error(
                        `${pending.method}: ${detail}${message.error.code != null ? ` (${message.error.code})` : ''}`,
                    ),
                );
            } else {
                pending.resolve(message.result ?? {});
            }
            return;
        }
        for (const listener of this.listeners) listener(message);
    }

    private onClosed(): void {
        if (this.closed) return;
        this.closed = true;
        for (const [, pending] of this.pending) pending.reject(new Error('CDP connection closed'));
        this.pending.clear();
        this.listeners.clear();
    }

    close(): void {
        this.socket.close();
    }
}

function describeRemoteObject(remote: any): string {
    if (!remote) return '';
    if (typeof remote.value === 'string') return remote.value;
    if (remote.value !== undefined) return String(remote.value);
    if (remote.unserializableValue !== undefined) return String(remote.unserializableValue);
    if (typeof remote.description === 'string') return remote.description;
    return remote.type === 'undefined' ? 'undefined' : '';
}

function serializeEvaluateArgument(value: any): string {
    if (value === undefined) return 'undefined';
    if (typeof value === 'function') return value.toString();
    try {
        const text = JSON.stringify(value);
        return text === undefined ? 'undefined' : text;
    } catch {
        return 'undefined';
    }
}

class CdpPage {
    private connection: CdpConnection;
    private browser: CdpBrowser;
    private sessionId: string;
    private targetId: string;
    private handlers = new Map<string, Set<EventHandler>>();
    private methodWaiters = new Map<string, Array<{ resolve: (value: any) => void; reject: (error: Error) => void }>>();
    private requests = new Map<string, { url: string; type: string }>();
    private mouseX = 0;
    private mouseY = 0;
    private mouseButtons = 0;
    private mouseButton = 'none';
    private viewportState = { width: 800, height: 600, deviceScaleFactor: 1, hasTouch: false, isMobile: false };
    defaultTimeout = 30000;

    constructor(browser: CdpBrowser, connection: CdpConnection, sessionId: string, targetId: string) {
        this.browser = browser;
        this.connection = connection;
        this.sessionId = sessionId;
        this.targetId = targetId;
    }

    async initialize(): Promise<void> {
        await this.send('Page.enable');
        await this.send('Runtime.enable');
        await this.send('Network.enable');
        await this.send('DOM.enable');
    }

    private send(method: string, params: any = {}): Promise<any> {
        return this.connection.send(method, params, this.sessionId);
    }

    setDefaultTimeout(timeout: number): void {
        this.defaultTimeout = timeout;
    }

    on(event: string, handler: EventHandler): void {
        let set = this.handlers.get(event);
        if (!set) {
            set = new Set();
            this.handlers.set(event, set);
        }
        set.add(handler);
    }

    off(event: string, handler: EventHandler): void {
        this.handlers.get(event)?.delete(handler);
    }

    private emit(event: string, ...args: any[]): void {
        const set = this.handlers.get(event);
        if (!set) return;
        for (const handler of [...set]) {
            try {
                handler(...args);
            } catch {
                /* listener errors must not break CDP dispatch */
            }
        }
    }

    private resolveWaiters(method: string, params: any): void {
        const waiters = this.methodWaiters.get(method);
        if (!waiters || waiters.length === 0) return;
        this.methodWaiters.delete(method);
        for (const waiter of waiters) waiter.resolve(params);
    }

    private waitForMethod(method: string, timeout: number): Promise<any> {
        return new Promise((resolve, reject) => {
            let waiters = this.methodWaiters.get(method);
            if (!waiters) {
                waiters = [];
                this.methodWaiters.set(method, waiters);
            }
            const timer = setTimeout(() => {
                const current = this.methodWaiters.get(method);
                if (!current) return;
                const index = current.findIndex((item) => item.resolve === settle.resolve);
                if (index >= 0) current.splice(index, 1);
                reject(new Error(`timed out waiting for ${method}`));
            }, timeout);
            const settle = {
                resolve: (value: any) => {
                    clearTimeout(timer);
                    resolve(value);
                },
                reject: (error: Error) => {
                    clearTimeout(timer);
                    reject(error);
                },
            };
            waiters.push(settle);
        });
    }

    dispatch(message: any): void {
        const method = String(message.method || '');
        const params = message.params || {};
        if (method === 'Runtime.consoleAPICalled') {
            const text = (params.args || []).map(describeRemoteObject).join(' ');
            this.emit('console', { type: () => String(params.type || 'log'), text: () => text });
        } else if (method === 'Runtime.exceptionThrown') {
            const details = params.exceptionDetails || {};
            const text =
                details.exception?.description || details.exception?.value || details.text || 'page exception';
            this.emit('pageerror', new Error(String(text)));
        } else if (method === 'Network.requestWillBeSent') {
            const request = params.request || {};
            if (params.requestId) {
                this.requests.set(String(params.requestId), {
                    url: String(request.url || ''),
                    type: String(params.type || ''),
                });
            }
        } else if (method === 'Network.responseReceived') {
            const response = params.response || {};
            const url = String(response.url || '');
            const status = Number(response.status || 0);
            this.emit('response', {
                url: () => url,
                status: () => status,
                ok: () => status >= 200 && status < 300,
                headers: () => response.headers || {},
                request: () => ({ url: () => url, method: () => String(params.type || '') }),
            });
        } else if (method === 'Network.loadingFinished') {
            this.requests.delete(String(params.requestId || ''));
        } else if (method === 'Network.loadingFailed') {
            const id = String(params.requestId || '');
            const info = this.requests.get(id);
            this.requests.delete(id);
            const errorText = String(params.errorText || 'failed');
            const url = info?.url || '';
            const resourceType = info?.type || String(params.type || '');
            this.emit('requestfailed', {
                url: () => url,
                resourceType: () => resourceType,
                failure: () => ({ errorText }),
            });
        }
        this.resolveWaiters(method, params);
    }

    async goto(url: string, options: { waitUntil?: string; timeout?: number } = {}): Promise<any> {
        const timeout = Number.isFinite(options.timeout) ? Number(options.timeout) : this.defaultTimeout;
        const waitUntil = options.waitUntil || 'load';
        const domContent = this.waitForMethod('Page.domContentEventFired', timeout);
        const loaded = waitUntil === 'load' ? this.waitForMethod('Page.loadEventFired', timeout) : null;
        const result = await this.send('Page.navigate', { url });
        if (result && result.errorText) {
            domContent.catch(() => {});
            loaded?.catch(() => {});
            throw new Error(`page.goto(${url}) failed: ${result.errorText}`);
        }
        await domContent;
        if (loaded) await loaded;
        if (waitUntil === 'networkidle0' || waitUntil === 'networkidle2') {
            const maxInflight = waitUntil === 'networkidle0' ? 0 : 2;
            await this.waitForNetworkIdle(maxInflight, timeout);
        }
        return { url: () => url };
    }

    private async waitForNetworkIdle(maxInflight: number, timeout: number): Promise<void> {
        const deadline = Date.now() + timeout;
        let idleSince = Date.now();
        while (Date.now() < deadline) {
            if (this.requests.size <= maxInflight) {
                if (Date.now() - idleSince >= 500) return;
            } else {
                idleSince = Date.now();
            }
            await new Promise((resolve) => setTimeout(resolve, 50));
        }
        throw new Error(`timed out waiting for network idle (${this.requests.size} inflight)`);
    }

    async setContent(html: string, _options: { waitUntil?: string; timeout?: number } = {}): Promise<void> {
        await this.evaluate((markup: string) => {
            document.open();
            document.write(markup);
            document.close();
        }, html);
        await new Promise((resolve) => setTimeout(resolve, 0));
    }

    async $(selector: string): Promise<any> {
        const exists = await this.evaluate((query: string) => Boolean(document.querySelector(query)), selector);
        if (!exists) return null;
        return {
            click: async () => this.click(selector),
            evaluate: async (pageFunction: any, ...args: any[]) => this.$eval(selector, pageFunction, ...args),
            uploadFile: async (...files: string[]) => {
                const result = await this.send('Runtime.evaluate', {
                    expression: `document.querySelector(${JSON.stringify(selector)})`,
                    returnByValue: false,
                });
                const objectId = result?.result?.objectId;
                if (!objectId) throw new Error(`No element found for selector: ${selector}`);
                await this.send('DOM.setFileInputFiles', { files: files.map(String), objectId });
            },
            dispose: async () => {},
        };
    }

    async $eval(selector: string, pageFunction: any, ...args: any[]): Promise<any> {
        const functionText = typeof pageFunction === 'function' ? pageFunction.toString() : String(pageFunction);
        return await this.evaluate(
            (query: string, fnSource: string, rest: any[]) => {
                const element = document.querySelector(query);
                if (!element) throw new Error(`No element found for selector: ${query}`);
                const fn = (0, eval)(`(${fnSource})`);
                return fn(element, ...rest);
            },
            selector,
            functionText,
            args,
        );
    }

    async $$eval(selector: string, pageFunction: any, ...args: any[]): Promise<any> {
        const functionText = typeof pageFunction === 'function' ? pageFunction.toString() : String(pageFunction);
        return await this.evaluate(
            (query: string, fnSource: string, rest: any[]) => {
                const elements = Array.from(document.querySelectorAll(query));
                const fn = (0, eval)(`(${fnSource})`);
                return fn(elements, ...rest);
            },
            selector,
            functionText,
            args,
        );
    }

    async setViewport(viewport: {
        width: number;
        height: number;
        deviceScaleFactor?: number;
        hasTouch?: boolean;
        isMobile?: boolean;
    }): Promise<void> {
        const width = Math.max(1, Math.round(viewport.width));
        const height = Math.max(1, Math.round(viewport.height));
        const deviceScaleFactor = viewport.deviceScaleFactor ?? 1;
        const mobile = Boolean(viewport.isMobile || viewport.hasTouch);
        this.viewportState = { width, height, deviceScaleFactor, hasTouch: Boolean(viewport.hasTouch), isMobile: mobile };
        await this.send('Emulation.setDeviceMetricsOverride', {
            width,
            height,
            deviceScaleFactor,
            mobile,
            screenWidth: width,
            screenHeight: height,
        });
        if (viewport.hasTouch !== undefined) {
            await this.send('Emulation.setTouchEmulationEnabled', {
                enabled: Boolean(viewport.hasTouch),
                ...(viewport.hasTouch ? { maxTouchPoints: 1 } : {}),
            });
        }
    }

    async emulateMediaFeatures(features: Array<{ name: string; value: string }>): Promise<void> {
        await this.send('Emulation.setEmulatedMedia', {
            features: (features || []).map((feature) => ({ name: String(feature.name), value: String(feature.value) })),
        });
    }

    async setJavaScriptEnabled(enabled: boolean): Promise<void> {
        await this.send('Emulation.setScriptExecutionDisabled', { value: !enabled });
    }

    viewport(): { width: number; height: number; deviceScaleFactor: number; hasTouch: boolean; isMobile: boolean } {
        return { ...this.viewportState };
    }

    async focus(selector: string): Promise<void> {
        const focused = await this.evaluate((query: string) => {
            const element = document.querySelector(query);
            if (!element) return false;
            (element as HTMLElement).focus();
            return true;
        }, selector);
        if (!focused) throw new Error(`No element found for selector: ${selector}`);
    }

    async type(selector: string, text: string): Promise<void> {
        await this.focus(selector);
        await this.keyboard.type(text);
    }

    async select(selector: string, ...values: string[]): Promise<string[]> {
        const selected = await this.evaluate(
            (query: string, wanted: string[]) => {
                const element = document.querySelector(query) as HTMLSelectElement | null;
                if (!element) throw new Error(`No element found for selector: ${query}`);
                const wantedSet = new Set(wanted);
                const chosen: string[] = [];
                for (const option of Array.from(element.options)) {
                    const active = wantedSet.has(option.value);
                    option.selected = active;
                    if (active) chosen.push(option.value);
                }
                element.dispatchEvent(new Event('input', { bubbles: true }));
                element.dispatchEvent(new Event('change', { bubbles: true }));
                return chosen;
            },
            selector,
            values,
        );
        return Array.isArray(selected) ? selected.map(String) : [];
    }

    async evaluateOnNewDocument(pageFunction: any, ...args: any[]): Promise<void> {
        const source = `(${typeof pageFunction === 'function' ? pageFunction.toString() : String(pageFunction)})(${args
            .map(serializeEvaluateArgument)
            .join(',')})`;
        await this.send('Page.addScriptToEvaluateOnNewDocument', { source });
    }

    async goBack(options: { waitUntil?: string; timeout?: number } = {}): Promise<any> {
        const timeout = Number.isFinite(options?.timeout) ? Number(options.timeout) : this.defaultTimeout;
        const history = await this.send('Page.getNavigationHistory');
        const entries = Array.isArray(history?.entries) ? history.entries : [];
        const currentIndex = Number(history?.currentIndex ?? -1);
        if (currentIndex <= 0 || currentIndex >= entries.length) return null;
        const entry = entries[currentIndex - 1];
        const waited =
            options?.waitUntil === 'load'
                ? this.waitForMethod('Page.loadEventFired', timeout)
                : Promise.race([this.waitForMethod('Page.loadEventFired', timeout), this.waitForMethod('Page.navigatedWithinDocument', timeout)]);
        waited.catch(() => {});
        await this.send('Page.navigateToHistoryEntry', { entryId: entry.id });
        await waited.catch(() => {});
        if (options?.waitUntil === 'networkidle0' || options?.waitUntil === 'networkidle2') {
            await this.waitForNetworkIdle(options.waitUntil === 'networkidle0' ? 0 : 2, timeout).catch(() => {});
        }
        return { url: () => String(entry.url || '') };
    }

    get mouse(): {
        move: (x: number, y: number, options?: { steps?: number }) => Promise<void>;
        down: (options?: { button?: string; clickCount?: number }) => Promise<void>;
        up: (options?: { button?: string; clickCount?: number }) => Promise<void>;
        click: (x: number, y: number, options?: { button?: string; clickCount?: number }) => Promise<void>;
        wheel: (options: { deltaX?: number; deltaY?: number }) => Promise<void>;
    } {
        return {
            move: (x, y, options = {}) => this.mouseMove(x, y, options),
            down: (options = {}) => this.mouseDown(options),
            up: (options = {}) => this.mouseUp(options),
            click: (x, y, options = {}) => this.mouseClick(x, y, options),
            wheel: (options) => this.mouseWheel(options),
        };
    }

    get keyboard(): {
        press: (key: string) => Promise<void>;
        down: (key: string) => Promise<void>;
        up: (key: string) => Promise<void>;
        type: (text: string) => Promise<void>;
    } {
        return {
            press: (key) => this.keyPress(key),
            down: (key) => this.keyEvent('keyDown', key),
            up: (key) => this.keyEvent('keyUp', key),
            type: async (text) => {
                for (const char of String(text)) await this.keyPress(char);
            },
        };
    }

    get touchscreen(): {
        tap: (x: number, y: number) => Promise<void>;
        touchStart: (x: number, y: number) => Promise<void>;
        touchMove: (x: number, y: number) => Promise<void>;
        touchEnd: () => Promise<void>;
    } {
        return {
            tap: async (x, y) => {
                await this.dispatchTouch('touchStart', [{ x, y, id: 1 }]);
                await this.dispatchTouch('touchEnd', []);
            },
            touchStart: (x, y) => this.dispatchTouch('touchStart', [{ x, y, id: 1 }]),
            touchMove: (x, y) => this.dispatchTouch('touchMove', [{ x, y, id: 1 }]),
            touchEnd: () => this.dispatchTouch('touchEnd', []),
        };
    }

    private buttonMask(button: string): number {
        if (button === 'left') return 1;
        if (button === 'right') return 2;
        if (button === 'middle') return 4;
        return 0;
    }

    private async dispatchMouse(
        type: string,
        x: number,
        y: number,
        button: string,
        buttons: number,
        clickCount = 0,
        extra: Record<string, unknown> = {},
    ): Promise<void> {
        await this.send('Input.dispatchMouseEvent', {
            type,
            x,
            y,
            button,
            buttons,
            clickCount,
            ...extra,
        });
    }

    private async mouseMove(x: number, y: number, options: { steps?: number } = {}): Promise<void> {
        const steps = Math.max(1, Math.floor(Number(options.steps) || 1));
        const startX = this.mouseX;
        const startY = this.mouseY;
        for (let step = 1; step <= steps; step += 1) {
            const nextX = startX + ((x - startX) * step) / steps;
            const nextY = startY + ((y - startY) * step) / steps;
            this.mouseX = nextX;
            this.mouseY = nextY;
            await this.dispatchMouse('mouseMoved', nextX, nextY, this.mouseButtons ? this.mouseButton : 'none', this.mouseButtons);
        }
    }

    private async mouseDown(options: { button?: string; clickCount?: number } = {}): Promise<void> {
        const button = options.button || 'left';
        this.mouseButton = button;
        this.mouseButtons |= this.buttonMask(button);
        await this.dispatchMouse('mousePressed', this.mouseX, this.mouseY, button, this.mouseButtons, options.clickCount ?? 1);
    }

    private async mouseUp(options: { button?: string; clickCount?: number } = {}): Promise<void> {
        const button = options.button || 'left';
        this.mouseButtons &= ~this.buttonMask(button);
        await this.dispatchMouse('mouseReleased', this.mouseX, this.mouseY, button, this.mouseButtons, options.clickCount ?? 1);
        if (!this.mouseButtons) this.mouseButton = 'none';
    }

    private async mouseClick(x: number, y: number, options: { button?: string; clickCount?: number } = {}): Promise<void> {
        await this.mouseMove(x, y);
        await this.mouseDown(options);
        await this.mouseUp(options);
    }

    private async mouseWheel(options: { deltaX?: number; deltaY?: number }): Promise<void> {
        await this.dispatchMouse('mouseWheel', this.mouseX, this.mouseY, 'none', this.mouseButtons, 0, {
            deltaX: options.deltaX ?? 0,
            deltaY: options.deltaY ?? 0,
        });
    }

    private keyDescriptor(key: string): {
        key: string;
        code: string;
        windowsVirtualKeyCode: number;
        text?: string;
    } {
        switch (key) {
            case 'ArrowLeft':
                return { key, code: key, windowsVirtualKeyCode: 37 };
            case 'ArrowUp':
                return { key, code: key, windowsVirtualKeyCode: 38 };
            case 'ArrowRight':
                return { key, code: key, windowsVirtualKeyCode: 39 };
            case 'ArrowDown':
                return { key, code: key, windowsVirtualKeyCode: 40 };
            case 'Enter':
                return { key: 'Enter', code: 'Enter', windowsVirtualKeyCode: 13, text: '\r' };
            case 'Escape':
                return { key: 'Escape', code: 'Escape', windowsVirtualKeyCode: 27 };
            case 'Backspace':
                return { key: 'Backspace', code: 'Backspace', windowsVirtualKeyCode: 8 };
            case 'Tab':
                return { key: 'Tab', code: 'Tab', windowsVirtualKeyCode: 9 };
            case 'Home':
                return { key: 'Home', code: 'Home', windowsVirtualKeyCode: 36 };
            case 'End':
                return { key: 'End', code: 'End', windowsVirtualKeyCode: 35 };
            case 'Space':
                return { key: ' ', code: 'Space', windowsVirtualKeyCode: 32, text: ' ' };
            case 'Delete':
                return { key: 'Delete', code: 'Delete', windowsVirtualKeyCode: 46 };
            default: {
                if (key.length === 1) {
                    const upper = key.toUpperCase();
                    const printable = key >= ' ' && key !== '\u007f';
                    const code = /^[A-Z]$/.test(upper) ? `Key${upper}` : /^[0-9]$/.test(key) ? `Digit${key}` : key === ' ' ? 'Space' : '';
                    return {
                        key,
                        code,
                        windowsVirtualKeyCode: upper.charCodeAt(0),
                        text: printable ? key : undefined,
                    };
                }
                return { key, code: key, windowsVirtualKeyCode: 0 };
            }
        }
    }

    private async keyEvent(type: 'keyDown' | 'keyUp', key: string): Promise<void> {
        const descriptor = this.keyDescriptor(key);
        const params: Record<string, unknown> = {
            type,
            key: descriptor.key,
            code: descriptor.code,
            windowsVirtualKeyCode: descriptor.windowsVirtualKeyCode,
            nativeVirtualKeyCode: descriptor.windowsVirtualKeyCode,
        };
        if (type === 'keyDown' && descriptor.text !== undefined) params.text = descriptor.text;
        await this.send('Input.dispatchKeyEvent', params);
    }

    private async keyPress(key: string): Promise<void> {
        await this.keyEvent('keyDown', key);
        await this.keyEvent('keyUp', key);
    }

    private async dispatchTouch(type: string, points: Array<{ x: number; y: number; id: number }>): Promise<void> {
        await this.send('Input.dispatchTouchEvent', {
            type,
            touchPoints: points.map((point) => ({ x: point.x, y: point.y, id: point.id, radiusX: 1, radiusY: 1, force: 1 })),
        });
    }

    async click(selector: string): Promise<void> {
        const point = await this.evaluate((query: string) => {
            const element = document.querySelector(query);
            if (!element) return null;
            element.scrollIntoView({ block: 'center', inline: 'center' });
            const rect = element.getBoundingClientRect();
            if (rect.width === 0 || rect.height === 0) return { x: 0, y: 0, fallback: true };
            return { x: rect.left + rect.width / 2, y: rect.top + rect.height / 2, fallback: false };
        }, selector);
        if (!point) throw new Error(`No element found for selector: ${selector}`);
        if (point.fallback) {
            await this.evaluate((query: string) => {
                (document.querySelector(query) as HTMLElement).click();
            }, selector);
            return;
        }
        await this.mouseClick(Number(point.x), Number(point.y));
    }

    async waitForSelector(selector: string, options: { timeout?: number } = {}): Promise<any> {
        const timeout = Number.isFinite(options?.timeout) ? Number(options?.timeout) : this.defaultTimeout;
        const deadline = Date.now() + timeout;
        while (Date.now() < deadline) {
            const found = await this.evaluate((query: string) => Boolean(document.querySelector(query)), selector);
            if (found) {
                return {
                    click: async () => this.click(selector),
                    evaluate: async (fn: any, ...args: any[]) => this.$eval(selector, fn, ...args),
                    dispose: async () => {},
                };
            }
            await new Promise((resolve) => setTimeout(resolve, 50));
        }
        throw new Error(`timed out waiting for selector: ${selector}`);
    }

    async waitForFunction(pageFunction: any, options?: any, ...args: any[]): Promise<any> {
        let timeout = this.defaultTimeout;
        let callArgs = args;
        if (options && typeof options === 'object' && !Array.isArray(options) && !(options instanceof RegExp)) {
            if (Number.isFinite(options.timeout)) timeout = Number(options.timeout);
        } else if (options !== undefined) {
            callArgs = [options, ...args];
        }
        const deadline = Date.now() + timeout;
        while (Date.now() < deadline) {
            const result = await this.evaluate(pageFunction, ...callArgs);
            if (result) return result;
            await new Promise((resolve) => setTimeout(resolve, 50));
        }
        throw new Error('timed out waiting for page function');
    }

    async evaluate(pageFunction: any, ...args: any[]): Promise<any> {
        const expression =
            typeof pageFunction === 'function'
                ? `(${pageFunction.toString()})(${args.map(serializeEvaluateArgument).join(',')})`
                : String(pageFunction);
        const response = await this.send('Runtime.evaluate', {
            expression,
            awaitPromise: true,
            returnByValue: true,
            userGesture: true,
        });
        if (response.exceptionDetails) {
            const details = response.exceptionDetails;
            const message =
                details.exception?.description || details.exception?.value || details.text || 'page evaluation failed';
            throw new Error(String(message));
        }
        const remote = response.result;
        if (!remote || remote.type === 'undefined') return undefined;
        if (remote.unserializableValue !== undefined) {
            const raw = String(remote.unserializableValue);
            if (raw === 'NaN') return Number.NaN;
            if (raw === 'Infinity') return Number.POSITIVE_INFINITY;
            if (raw === '-Infinity') return Number.NEGATIVE_INFINITY;
            if (raw === '-0') return -0;
            return raw;
        }
        return 'value' in remote ? remote.value : undefined;
    }

    async content(): Promise<string> {
        return String(
            await this.evaluate(() => {
                const doctype = document.doctype ? `<!DOCTYPE ${document.doctype.name}>\n` : '';
                return doctype + (document.documentElement ? document.documentElement.outerHTML : '');
            }),
        );
    }

    async screenshot(options: { path?: string; fullPage?: boolean } = {}): Promise<Buffer> {
        const params: any = { format: 'png', captureBeyondViewport: Boolean(options.fullPage) };
        if (options.fullPage) {
            try {
                const metrics = await this.send('Page.getLayoutMetrics');
                const size = metrics.cssContentSize || metrics.contentSize;
                if (size && size.width > 0 && size.height > 0) {
                    params.clip = { x: 0, y: 0, width: size.width, height: size.height, scale: 1 };
                }
            } catch {
                /* fall back to viewport capture */
            }
        }
        const result = await this.send('Page.captureScreenshot', params);
        const buffer = Buffer.from(String(result.data || ''), 'base64');
        if (options.path) fs.writeFileSync(options.path, buffer);
        return buffer;
    }

    async close(): Promise<void> {
        try {
            await this.connection.send('Target.closeTarget', { targetId: this.targetId });
        } catch {
            /* ignore */
        }
        this.browser.forgetPage(this.sessionId);
    }
}

/** Puppeteer-shaped browser facade used by the VMZ Browser Host. */
export class CdpBrowser {
    private connection: CdpConnection;
    private pages = new Map<string, CdpPage>();
    private child: ChildProcess | null = null;
    private closed = false;

    private constructor(connection: CdpConnection, child: ChildProcess | null) {
        this.connection = connection;
        this.child = child;
        connection.onEvent((message) => {
            if (!message) return;
            if (message.sessionId) {
                this.pages.get(String(message.sessionId))?.dispatch(message);
                return;
            }
            if (message.method === 'Target.detachedFromTarget') {
                this.pages.delete(String(message.params?.sessionId || ''));
            }
        });
    }

    static async attach(endpoint: string, child: ChildProcess | null = null): Promise<CdpBrowser> {
        const connection = await CdpConnection.open(endpoint);
        return new CdpBrowser(connection, child);
    }

    forgetPage(sessionId: string): void {
        this.pages.delete(sessionId);
    }

    async version(): Promise<string> {
        const info = await this.connection.send('Browser.getVersion');
        return String(info?.product || '');
    }

    async newPage(): Promise<CdpPage> {
        if (this.closed) throw new Error('browser is closed');
        const target = await this.connection.send('Target.createTarget', { url: 'about:blank' });
        const targetId = String(target.targetId);
        const attached = await this.connection.send('Target.attachToTarget', { targetId, flatten: true });
        const sessionId = String(attached.sessionId);
        const page = new CdpPage(this, this.connection, sessionId, targetId);
        this.pages.set(sessionId, page);
        await page.initialize();
        return page;
    }

    async close(): Promise<void> {
        if (this.closed) return;
        this.closed = true;
        try {
            await this.connection.send('Browser.close');
        } catch {
            /* ignore */
        }
        try {
            this.connection.close();
        } catch {
            /* ignore */
        }
        if (this.child) {
            try {
                this.child.kill();
            } catch {
                /* ignore */
            }
        }
    }

    async disconnect(): Promise<void> {
        if (this.closed) return;
        this.closed = true;
        try {
            this.connection.close();
        } catch {
            /* ignore */
        }
    }
}

function httpGetJson(url: string, timeoutMs: number): Promise<any> {
    return new Promise((resolve, reject) => {
        const request = http.get(url, { timeout: timeoutMs }, (response) => {
            const chunks: Buffer[] = [];
            response.on('data', (chunk: Buffer) => chunks.push(chunk));
            response.on('end', () => {
                try {
                    resolve(JSON.parse(Buffer.concat(chunks).toString('utf8')));
                } catch (error) {
                    reject(error instanceof Error ? error : new Error(String(error)));
                }
            });
        });
        request.on('timeout', () => {
            request.destroy(new Error(`timed out fetching ${url}`));
        });
        request.on('error', reject);
    });
}

/** Attaches to a running Chrome using a `browserWSEndpoint` or a `browserURL`. */
export async function connect(options: {
    browserWSEndpoint?: string;
    browserURL?: string;
    protocolTimeout?: number;
}): Promise<CdpBrowser> {
    let endpoint = options?.browserWSEndpoint;
    if (!endpoint) {
        if (!options?.browserURL) throw new Error('connect requires browserWSEndpoint or browserURL');
        const base = options.browserURL.replace(/\/+$/, '');
        const version = await httpGetJson(`${base}/json/version`, options.protocolTimeout || 30000);
        endpoint = String(version?.webSocketDebuggerUrl || '');
        if (!endpoint) throw new Error(`Chrome did not report webSocketDebuggerUrl at ${base}/json/version`);
    }
    return CdpBrowser.attach(endpoint, null);
}

/** Launches Chrome with remote debugging and returns the CDP browser facade. */
export async function launch(options: {
    executablePath?: string;
    headless?: boolean;
    args?: string[];
    dumpio?: boolean;
    protocolTimeout?: number;
}): Promise<CdpBrowser> {
    const executablePath = options?.executablePath;
    if (!executablePath) throw new Error('launch requires executablePath');
    const args = Array.isArray(options.args) ? options.args.map(String) : [];
    const headless = options?.headless !== false;
    if (headless && !args.some((arg) => arg.startsWith('--headless'))) args.push('--headless=new');
    if (!args.some((arg) => arg.startsWith('--remote-debugging-'))) args.push('--remote-debugging-port=0');
    const child = spawn(executablePath, args, { stdio: ['ignore', 'pipe', 'pipe'], env: { ...process.env } });
    const endpoint = await new Promise<string>((resolve, reject) => {
        let stderrTail = '';
        let settled = false;
        const timer = setTimeout(() => {
            if (settled) return;
            settled = true;
            reject(new Error(`Chrome did not expose a DevTools endpoint in time${stderrTail ? `: ${stderrTail.slice(-500)}` : ''}`));
        }, options?.protocolTimeout || 30000);
        const finish = (error: Error | null, value?: string): void => {
            if (settled) return;
            settled = true;
            clearTimeout(timer);
            if (error) reject(error);
            else resolve(value as string);
        };
        child.on('error', (error) => finish(error instanceof Error ? error : new Error(String(error))));
        child.on('exit', (code, signal) => {
            finish(new Error(`Chrome exited before DevTools was ready (code=${code ?? 'null'}, signal=${signal ?? 'null'})${stderrTail ? `: ${stderrTail.slice(-500)}` : ''}`));
        });
        child.stderr?.on('data', (chunk: Buffer) => {
            const text = chunk.toString('utf8');
            if (options?.dumpio) process.stderr.write(text);
            stderrTail = (stderrTail + text).slice(-4000);
            const match = /DevTools listening on (ws:\/\/\S+)/.exec(text);
            if (match) finish(null, match[1]);
        });
        child.stdout?.on('data', (chunk: Buffer) => {
            if (options?.dumpio) process.stdout.write(chunk);
        });
    }).catch((error) => {
        try {
            child.kill();
        } catch {
            /* ignore */
        }
        throw error;
    });
    try {
        return await CdpBrowser.attach(endpoint, child);
    } catch (error) {
        try {
            child.kill();
        } catch {
            /* ignore */
        }
        throw error;
    }
}
