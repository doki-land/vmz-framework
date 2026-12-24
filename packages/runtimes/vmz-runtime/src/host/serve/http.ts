import { existsSync, readFileSync } from 'node:fs';
import http from 'node:http';
import path from 'node:path';
import { handleNodeRequest } from '../../faces/vmz-runtime.js';
import { SHUTDOWN_TIMEOUT_MS } from './constants.js';
import { abortReload, commitReload, normalizeDevError, notifySse, prepareReload } from './hmr-dev.js';
import { renderPage, renderPageStream } from './page-render.js';
import { serveState } from './state.js';

function readRequestBody(req: http.IncomingMessage) {
    return new Promise<string>((resolve, reject) => {
        const chunks: Buffer[] = [];
        req.on('data', (c) => chunks.push(c));
        req.on('end', () => resolve(Buffer.concat(chunks).toString('utf8')));
        req.on('error', reject);
    });
}

interface DevRedirectRule {
    from?: unknown;
    to?: unknown;
    status?: unknown;
}

/**
 * Dev parity with `vmz serve --profile static`: apply explicit `public/_redirects`
 * rules projected by the dev session into `_vmz/dev-redirects.json`.
 */
function applyDevRedirect(url: URL, res: http.ServerResponse): boolean {
    if (!serveState.isDev || url.pathname.startsWith('/__vmz/')) return false;
    const rulesPath = path.join(serveState.distDir, '_vmz', 'dev-redirects.json');
    if (!existsSync(rulesPath)) return false;
    let rules: DevRedirectRule[];
    try {
        const raw = JSON.parse(readFileSync(rulesPath, 'utf8'));
        if (!Array.isArray(raw)) return false;
        rules = raw;
    } catch {
        return false;
    }
    let pathname: string;
    try {
        pathname = decodeURIComponent(url.pathname || '/');
    } catch {
        return false;
    }
    const normalized = pathname.replace(/\/+$/, '') || '/';
    for (const rule of rules) {
        const pattern = String(rule?.from || '').replace(/\/+$/, '') || '/';
        /** @type {Record<string, string>} */
        const params: Record<string, string> = {};
        if (pattern.includes(':')) {
            const fromSegments = pattern.split('/').filter(Boolean);
            const pathSegments = normalized.split('/').filter(Boolean);
            if (fromSegments.length !== pathSegments.length) continue;
            let matched = true;
            for (let i = 0; i < fromSegments.length; i += 1) {
                const segment = fromSegments[i];
                if (segment.startsWith(':')) params[segment.slice(1)] = pathSegments[i];
                else if (segment !== pathSegments[i]) {
                    matched = false;
                    break;
                }
            }
            if (!matched) continue;
        } else if (pattern !== normalized) {
            continue;
        }
        const target = String(rule?.to || '').replace(/:([A-Za-z_][A-Za-z0-9_]*)/g, (token, key: string) => {
            if (!Object.hasOwn(params, key)) return token;
            return encodeURIComponent(params[key]);
        });
        const status = Number(rule?.status) || 301;
        res.writeHead(status, { Location: target });
        res.end();
        return true;
    }
    return false;
}

async function gracefulShutdown(signal: string) {
    if (serveState.shuttingDown) return;
    serveState.shuttingDown = true;
    serveState.ready = false;
    console.log(`vmz serve: ${signal} — draining in-flight=${serveState.inFlight} timeout=${SHUTDOWN_TIMEOUT_MS}ms`);
    serveState.server?.close();
    const start = Date.now();
    while (serveState.inFlight > 0 && Date.now() - start < SHUTDOWN_TIMEOUT_MS) {
        await new Promise((r) => setTimeout(r, 25));
    }
    for (const client of serveState.sseClients) {
        try {
            client.end();
        } catch {
            /* ignore */
        }
    }
    serveState.sseClients.clear();
    process.exit(serveState.inFlight > 0 ? 1 : 0);
}

export function startServeHttp() {
    serveState.server = http.createServer((req, res) => {
        const url = new URL(req.url || '/', `http://${serveState.host}:${serveState.port}`);

        if (url.pathname === '/__vmz/health' && req.method === 'GET') {
            res.writeHead(200, { 'content-type': 'application/json', 'cache-control': 'no-store' });
            res.end(JSON.stringify({ status: 'ok', shuttingDown: serveState.shuttingDown, inFlight: serveState.inFlight }));
            return;
        }
        if (url.pathname === '/__vmz/ready' && req.method === 'GET') {
            if (!serveState.ready || serveState.shuttingDown) {
                res.writeHead(503, { 'content-type': 'application/json', 'cache-control': 'no-store' });
                res.end(JSON.stringify({ status: 'not-ready', ready: serveState.ready, shuttingDown: serveState.shuttingDown }));
                return;
            }
            res.writeHead(200, { 'content-type': 'application/json', 'cache-control': 'no-store' });
            res.end(JSON.stringify({ status: 'ready', ready: true, inFlight: serveState.inFlight }));
            return;
        }

        if (serveState.shuttingDown) {
            res.writeHead(503, { 'content-type': 'application/json', 'cache-control': 'no-store' });
            res.end(JSON.stringify({ status: 'shutting-down' }));
            return;
        }
        // Dev host listens before the CLI's two-phase prepare/commit finishes. Requests
        // from a browser opened during that window should wait for the first publish
        // instead of hitting an empty page catalog and getting a spurious 500.
        if (serveState.isDev && !serveState.ready && !serveState.lastDevError && !url.pathname.startsWith('/__vmz/')) {
            res.writeHead(503, {
                'content-type': 'text/html; charset=utf-8',
                'cache-control': 'no-store',
                'retry-after': '1',
            });
            res.end('<!DOCTYPE html><html><head><meta charset="utf-8"><meta http-equiv="refresh" content="1"><title>VMZ dev starting</title></head><body><p>VMZ dev server is starting…</p></body></html>');
            return;
        }

        if (applyDevRedirect(url, res)) return;

        serveState.inFlight += 1;
        let settled = false;
        const done = () => {
            if (settled) return;
            settled = true;
            serveState.inFlight = Math.max(0, serveState.inFlight - 1);
        };
        res.on('finish', done);
        res.on('close', done);

        if (url.pathname === '/__vmz/reload' && req.method === 'POST') {
            readRequestBody(req)
                .then((raw) => {
                    let body: Record<string, unknown> = {};
                    try {
                        body = raw ? (JSON.parse(String(raw)) as Record<string, unknown>) : {};
                    } catch {
                        body = {};
                    }
                    // dev 两阶段：prepare 写入口 → CLI 侧 `vmz-pack` → commit 发布。
                    // 未带 phase 的请求不属于 v0 合同，直接拒绝而不是猜测阶段。
                    const phase = body.phase;
                    if (phase === 'prepare') {
                        return prepareReload({ payload: body.payload as Record<string, unknown> | undefined }).then((info) => ({
                            phase,
                            info,
                        }));
                    }
                    if (phase === 'commit') {
                        return { phase, info: commitReload() };
                    }
                    if (phase === 'abort') {
                        const rawError = body.error as { message?: string; stack?: string } | undefined;
                        abortReload(new Error(rawError?.message || 'pack failed'));
                        return { phase, info: { ok: true } };
                    }
                    throw Object.assign(new Error('reload: unknown phase'), { statusCode: 400 });
                })
                .then(({ phase, info }) => {
                    res.writeHead(200, { 'content-type': 'application/json' });
                    res.end(JSON.stringify({ ok: true, phase, ...info }));
                })
                .catch((err) => {
                    console.error('vmz serve: reload failed', err);
                    serveState.lastDevError = normalizeDevError(err);
                    notifySse(
                        JSON.stringify({
                            type: 'error',
                            message: serveState.lastDevError.message,
                            stack: serveState.lastDevError.stack,
                            at: serveState.lastDevError.at,
                        }),
                    );
                    res.writeHead(500, { 'content-type': 'application/json' });
                    res.end(JSON.stringify({ ok: false, error: serveState.lastDevError.message }));
                });
            return;
        }
        if (url.pathname === '/__vmz/events' && req.method === 'GET') {
            res.writeHead(200, {
                'content-type': 'text/event-stream',
                'cache-control': 'no-cache',
                connection: 'keep-alive',
            });
            res.write(': connected\n\n');
            serveState.sseClients.add(res);
            req.on('close', () => {
                serveState.sseClients.delete(res);
            });
            return;
        }
        handleNodeRequest(req, res, { distDir: serveState.distDir, renderPage, renderPageStream });
    });

    serveState.server.listen(serveState.port, serveState.host, () => {
        console.log(`vmz serve http://${serveState.host}:${serveState.port} (dist=${serveState.distDir}${serveState.isDev ? ', dev' : ''})`);
    });

    process.on('SIGTERM', () => {
        void gracefulShutdown('SIGTERM');
    });
    process.on('SIGINT', () => {
        void gracefulShutdown('SIGINT');
    });
}
