/**
 * In-tree SSR DOM document.
 *
 * Server rendering builds a DOM tree and serializes it; this module provides
 * the minimal host-neutral node model the SSR pipeline and generated row
 * kernels consume: elements, text, comments, fragments, `<template>`
 * parsing/serialization, attributes, `classList`/`style`/`dataset`, cloning,
 * tree mutation and a small selector subset. It has no external dependency and
 * no `node:` imports, so browser graphs importing SSR helpers stay clean.
 */

const HTML_NS = 'http://www.w3.org/1999/xhtml';
const SVG_NS = 'http://www.w3.org/2000/svg';
const MATH_NS = 'http://www.w3.org/1998/Math/MathML';

const VOID_TAGS = new Set([
    'area',
    'base',
    'br',
    'col',
    'embed',
    'hr',
    'img',
    'input',
    'link',
    'meta',
    'param',
    'source',
    'track',
    'wbr',
]);

const RAW_TEXT_TAGS = new Set(['script', 'style']);

const ELEMENT_NODE = 1;
const TEXT_NODE = 3;
const COMMENT_NODE = 8;
const DOCUMENT_NODE = 9;
const DOCUMENT_FRAGMENT_NODE = 11;

function decodeHtmlEntities(raw: string): string {
    if (!raw || raw.indexOf('&') < 0) return raw;
    return raw.replace(/&(#x?[0-9a-fA-F]+|[a-zA-Z][a-zA-Z0-9]+);/g, (match, entity: string) => {
        switch (entity) {
            case 'amp':
                return '&';
            case 'lt':
                return '<';
            case 'gt':
                return '>';
            case 'quot':
                return '"';
            case 'apos':
                return "'";
            case 'nbsp':
                return '\u00a0';
            case 'copy':
                return '\u00a9';
            default:
                if (entity[0] === '#') {
                    const hex = entity[1] === 'x' || entity[1] === 'X';
                    const code = hex ? parseInt(entity.slice(2), 16) : parseInt(entity.slice(1), 10);
                    if (Number.isFinite(code) && code > 0 && code <= 0x10ffff) {
                        try {
                            return String.fromCodePoint(code);
                        } catch {
                            return match;
                        }
                    }
                }
                return match;
        }
    });
}

function escapeHtmlText(text: string): string {
    return text.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;');
}

function escapeHtmlAttribute(value: string): string {
    return value
        .replace(/&/g, '&amp;')
        .replace(/"/g, '&quot;')
        .replace(/</g, '&lt;')
        .replace(/>/g, '&gt;');
}

function toKebabCase(property: string): string {
    if (property.startsWith('--')) return property;
    return property.replace(/[A-Z]/g, (char) => '-' + char.toLowerCase()).replace(/^ms-/, '-ms-');
}

interface MutationObservation {
    target: any;
    options: any;
}

const activeMutationObservers = new Set<any>();
const pendingMutationRecords = new Map<any, any[]>();
let mutationFlushScheduled = false;

function isAncestorNode(ancestor: any, node: any): boolean {
    let current = node?.parentNode;
    while (current) {
        if (current === ancestor) return true;
        current = current.parentNode;
    }
    return false;
}

function notifyDomMutation(
    target: any,
    type: 'childList' | 'characterData' | 'attributes',
    attributeName?: string,
): void {
    if (activeMutationObservers.size === 0) return;
    for (const observer of activeMutationObservers) {
        for (const observation of observer._observations as MutationObservation[]) {
            const related =
                observation.target === target ||
                (observation.options?.subtree && isAncestorNode(observation.target, target));
            if (!related) continue;
            const enabled =
                (type === 'childList' && observation.options?.childList) ||
                (type === 'characterData' && observation.options?.characterData) ||
                (type === 'attributes' && observation.options?.attributes);
            if (!enabled) continue;
            if (
                type === 'attributes' &&
                Array.isArray(observation.options?.attributeFilter) &&
                !observation.options.attributeFilter.includes(attributeName)
            ) {
                continue;
            }
            let records = pendingMutationRecords.get(observer);
            if (!records) {
                records = [];
                pendingMutationRecords.set(observer, records);
            }
            records.push({ type, target, attributeName: attributeName ?? null });
        }
    }
    if (pendingMutationRecords.size > 0 && !mutationFlushScheduled) {
        mutationFlushScheduled = true;
        const flush = () => {
            mutationFlushScheduled = false;
            const entries = [...pendingMutationRecords.entries()];
            pendingMutationRecords.clear();
            for (const [observer, records] of entries) {
                if (!observer._active) continue;
                try {
                    observer._callback(records, observer);
                } catch {
                    /* observer errors must not break DOM mutations */
                }
            }
        };
        const scheduler = (globalThis as any).queueMicrotask;
        if (typeof scheduler === 'function') scheduler(flush);
        else Promise.resolve().then(flush);
    }
}

class MiniMutationObserver {
    private _callback: Function;
    _observations: MutationObservation[] = [];
    _active = false;

    constructor(callback: Function) {
        this._callback = typeof callback === 'function' ? callback : () => {};
    }

    observe(target: any, options: any = {}): void {
        if (!target) return;
        this._observations = this._observations.filter((item) => item.target !== target);
        this._observations.push({ target, options: options || {} });
        this._active = true;
        activeMutationObservers.add(this);
    }

    disconnect(): void {
        this._observations = [];
        this._active = false;
        activeMutationObservers.delete(this);
        pendingMutationRecords.delete(this);
    }

    takeRecords(): any[] {
        const records = pendingMutationRecords.get(this) || [];
        pendingMutationRecords.delete(this);
        return records;
    }
}

class MiniNode {
    nodeType: number;
    nodeName = '';
    parentNode: any = null;
    ownerDocument: any = null;
    childNodes: any[] = [];
    _listeners: Map<string, Set<Function>> | null = null;

    constructor(nodeType: number, nodeName: string) {
        this.nodeType = nodeType;
        this.nodeName = nodeName;
    }

    get parentElement(): any {
        const parent = this.parentNode;
        return parent && parent.nodeType === ELEMENT_NODE ? parent : null;
    }

    get firstChild(): any {
        return this.childNodes.length > 0 ? this.childNodes[0] : null;
    }

    get lastChild(): any {
        return this.childNodes.length > 0 ? this.childNodes[this.childNodes.length - 1] : null;
    }

    get previousSibling(): any {
        const parent = this.parentNode;
        if (!parent) return null;
        const index = parent.childNodes.indexOf(this);
        return index > 0 ? parent.childNodes[index - 1] : null;
    }

    get nextSibling(): any {
        const parent = this.parentNode;
        if (!parent) return null;
        const index = parent.childNodes.indexOf(this);
        return index >= 0 && index + 1 < parent.childNodes.length ? parent.childNodes[index + 1] : null;
    }

    get isConnected(): boolean {
        let current: any = this;
        while (current) {
            if (current.nodeType === DOCUMENT_NODE) return true;
            current = current.parentNode;
        }
        return false;
    }

    get nodeValue(): any {
        return null;
    }

    set nodeValue(_value: any) {
        /* elements, documents and fragments have no node value */
    }

    get textContent(): string {
        let out = '';
        for (const child of this.childNodes) {
            if (child.nodeType === TEXT_NODE) out += child.data;
            else if (child.nodeType === ELEMENT_NODE) out += child.textContent;
        }
        return out;
    }

    set textContent(value: any) {
        const text = value === null || value === undefined ? '' : String(value);
        for (const child of this.childNodes.slice()) this.removeChild(child);
        if (text !== '') {
            const node = new MiniTextNode(text);
            node.ownerDocument = this.ownerDocument;
            this.insertBefore(node, null);
        }
    }

    appendChild(node: any): any {
        return this.insertBefore(node, null);
    }

    insertBefore(node: any, reference: any): any {
        if (!node) return node;
        if (node === reference) return node;
        if (node.nodeType === DOCUMENT_FRAGMENT_NODE) {
            for (const child of node.childNodes.slice()) this.insertBefore(child, reference);
            return node;
        }
        if (node.parentNode) node.parentNode.removeChild(node);
        if (!node.ownerDocument && this.ownerDocument) node.ownerDocument = this.ownerDocument;
        const referenceIndex = reference ? this.childNodes.indexOf(reference) : -1;
        if (referenceIndex >= 0) this.childNodes.splice(referenceIndex, 0, node);
        else this.childNodes.push(node);
        node.parentNode = this;
        if (typeof node.connectedCallback === 'function') {
            try {
                node.connectedCallback();
            } catch {
                /* custom element errors must not break DOM insertion */
            }
        }
        notifyDomMutation(this, 'childList');
        return node;
    }

    removeChild(node: any): any {
        const index = this.childNodes.indexOf(node);
        if (index >= 0) {
            this.childNodes.splice(index, 1);
            node.parentNode = null;
            if (typeof node.disconnectedCallback === 'function') {
                try {
                    node.disconnectedCallback();
                } catch {
                    /* custom element errors must not break DOM removal */
                }
            }
            notifyDomMutation(this, 'childList');
        }
        return node;
    }

    replaceChild(newNode: any, oldNode: any): any {
        this.insertBefore(newNode, oldNode);
        this.removeChild(oldNode);
        return oldNode;
    }

    append(...nodes: any[]): void {
        for (const node of nodes) {
            this.insertBefore(typeof node === 'string' ? createTextLike(node, this.ownerDocument) : node, null);
        }
    }

    prepend(...nodes: any[]): void {
        const first = this.firstChild;
        for (const node of nodes) {
            this.insertBefore(typeof node === 'string' ? createTextLike(node, this.ownerDocument) : node, first);
        }
    }

    replaceChildren(...nodes: any[]): void {
        for (const child of this.childNodes.slice()) this.removeChild(child);
        this.append(...nodes);
    }

    before(...nodes: any[]): void {
        const parent = this.parentNode;
        if (!parent) return;
        for (const node of nodes) {
            parent.insertBefore(typeof node === 'string' ? createTextLike(node, this.ownerDocument) : node, this);
        }
    }

    after(...nodes: any[]): void {
        const parent = this.parentNode;
        if (!parent) return;
        const reference = this.nextSibling;
        for (const node of nodes) {
            parent.insertBefore(typeof node === 'string' ? createTextLike(node, this.ownerDocument) : node, reference);
        }
    }

    replaceWith(...nodes: any[]): void {
        const parent = this.parentNode;
        if (!parent) return;
        for (const node of nodes) {
            parent.insertBefore(typeof node === 'string' ? createTextLike(node, this.ownerDocument) : node, this);
        }
        parent.removeChild(this);
    }

    remove(): void {
        if (this.parentNode) this.parentNode.removeChild(this);
    }

    contains(node: any): boolean {
        let current = node;
        while (current) {
            if (current === this) return true;
            current = current.parentNode;
        }
        return false;
    }

    getRootNode(): any {
        let current: any = this;
        while (current.parentNode) current = current.parentNode;
        return current;
    }

    addEventListener(type: string, listener: Function): void {
        if (typeof listener !== 'function') return;
        if (!this._listeners) this._listeners = new Map();
        let set = this._listeners.get(type);
        if (!set) {
            set = new Set();
            this._listeners.set(type, set);
        }
        set.add(listener);
    }

    removeEventListener(type: string, listener: Function): void {
        this._listeners?.get(type)?.delete(listener);
    }

    dispatchEvent(event: any): boolean {
        const actual = event || { type: '' };
        if (actual.target === undefined || actual.target === null) actual.target = this;
        if (typeof actual.stopPropagation !== 'function') {
            actual.stopPropagation = function stopPropagation(this: any) {
                this._stopped = true;
            };
        }
        if (typeof actual.preventDefault !== 'function') {
            actual.preventDefault = function preventDefault(this: any) {
                this.defaultPrevented = true;
            };
        }
        const bubbles = actual.bubbles !== false;
        let current: any = this;
        while (current) {
            actual.currentTarget = current;
            if (current._listeners) {
                for (const listener of [...(current._listeners.get(actual.type) || [])]) {
                    listener.call(current, actual);
                }
            }
            if (typeof current['on' + actual.type] === 'function') {
                current['on' + actual.type].call(current, actual);
            }
            if (!bubbles || actual._stopped) break;
            current = current.parentNode;
        }
        actual.currentTarget = null;
        return actual.defaultPrevented !== true;
    }

    cloneNode(_deep = false): any {
        return null;
    }
}

function createTextLike(text: string, ownerDocument: any): MiniTextNode {
    const node = new MiniTextNode(text);
    node.ownerDocument = ownerDocument;
    return node;
}

class MiniTextNode extends MiniNode {
    data: string;

    constructor(data: string) {
        super(TEXT_NODE, '#text');
        this.data = data === null || data === undefined ? '' : String(data);
    }

    get nodeValue(): string {
        return this.data;
    }

    set nodeValue(value: any) {
        this.data = value === null || value === undefined ? '' : String(value);
        notifyDomMutation(this, 'characterData');
    }

    get textContent(): string {
        return this.data;
    }

    set textContent(value: any) {
        this.data = value === null || value === undefined ? '' : String(value);
        notifyDomMutation(this, 'characterData');
    }

    get length(): number {
        return this.data.length;
    }

    cloneNode(): MiniTextNode {
        const clone = new MiniTextNode(this.data);
        clone.ownerDocument = this.ownerDocument;
        return clone;
    }
}

class MiniCommentNode extends MiniNode {
    data: string;

    constructor(data: string) {
        super(COMMENT_NODE, '#comment');
        this.data = data === null || data === undefined ? '' : String(data);
    }

    get nodeValue(): string {
        return this.data;
    }

    set nodeValue(value: any) {
        this.data = value === null || value === undefined ? '' : String(value);
    }

    get textContent(): string {
        return this.data;
    }

    set textContent(value: any) {
        this.data = value === null || value === undefined ? '' : String(value);
    }

    cloneNode(): MiniCommentNode {
        const clone = new MiniCommentNode(this.data);
        clone.ownerDocument = this.ownerDocument;
        return clone;
    }
}

class MiniDocumentFragment extends MiniNode {
    constructor() {
        super(DOCUMENT_FRAGMENT_NODE, '#document-fragment');
    }

    get innerHTML(): string {
        return serializeChildren(this);
    }

    set innerHTML(value: any) {
        for (const child of this.childNodes.slice()) this.removeChild(child);
        parseHtmlFragment(String(value ?? ''), this.ownerDocument, this);
    }

    get children(): any[] {
        return this.childNodes.filter((child) => child.nodeType === ELEMENT_NODE);
    }

    get firstElementChild(): any {
        return this.childNodes.find((child) => child.nodeType === ELEMENT_NODE) || null;
    }

    get lastElementChild(): any {
        for (let index = this.childNodes.length - 1; index >= 0; index--) {
            if (this.childNodes[index].nodeType === ELEMENT_NODE) return this.childNodes[index];
        }
        return null;
    }

    get childElementCount(): number {
        return this.children.length;
    }

    querySelector(selector: string): any {
        return querySelectorIn(this, selector);
    }

    querySelectorAll(selector: string): any[] {
        return querySelectorAllIn(this, selector);
    }

    getElementById(id: string): any {
        return findElementById(this, id);
    }

    cloneNode(deep = false): MiniDocumentFragment {
        const clone = new MiniDocumentFragment();
        clone.ownerDocument = this.ownerDocument;
        if (deep) {
            for (const child of this.childNodes) clone.appendChild(child.cloneNode(true));
        }
        return clone;
    }
}

function normalizeAttributeName(element: MiniElement, name: string): string {
    const raw = String(name);
    if (!raw) return raw;
    if (element.namespaceURI === SVG_NS || (element.namespaceURI && element.namespaceURI !== HTML_NS)) {
        if (raw.startsWith('xlink:')) return raw;
        return raw;
    }
    return raw.toLowerCase();
}

function createClassList(element: MiniElement): any {
    const read = (): string[] =>
        (element.getAttribute('class') || '')
            .split(/\s+/)
            .filter(Boolean);
    const write = (tokens: string[]): void => {
        const value = tokens.join(' ');
        if (value) element.setAttribute('class', value);
        else element.removeAttribute('class');
    };
    return {
        add(...names: string[]): void {
            const list = read();
            for (const name of names) {
                const token = String(name).trim();
                if (token && !list.includes(token)) list.push(token);
            }
            write(list);
        },
        remove(...names: string[]): void {
            const drop = new Set(names.map(String));
            write(read().filter((token) => !drop.has(token)));
        },
        contains(name: string): boolean {
            return read().includes(String(name));
        },
        toggle(name: string, force?: boolean): boolean {
            const exists = read().includes(String(name));
            const want = force === undefined ? !exists : Boolean(force);
            if (want) this.add(name);
            else this.remove(name);
            return want;
        },
        replace(oldName: string, newName: string): boolean {
            const list = read();
            const index = list.indexOf(String(oldName));
            if (index < 0) return false;
            list[index] = String(newName);
            write(list);
            return true;
        },
        get value(): string {
            return read().join(' ');
        },
        set value(value: any) {
            write(String(value || '').split(/\s+/).filter(Boolean));
        },
        get length(): number {
            return read().length;
        },
        item(index: number): string | null {
            return read()[index] ?? null;
        },
        forEach(callback: Function, thisArg?: any): void {
            for (const token of read()) callback.call(thisArg, token, token);
        },
        toString(): string {
            return read().join(' ');
        },
        [Symbol.iterator](): IterableIterator<string> {
            return read()[Symbol.iterator]();
        },
    };
}

function createStyleDeclaration(element: MiniElement): any {
    let declarations = new Map<string, string>();
    const parse = (raw: string): void => {
        declarations = new Map();
        for (const part of String(raw).split(';')) {
            const colon = part.indexOf(':');
            if (colon < 0) continue;
            const name = part.slice(0, colon).trim().toLowerCase();
            const value = part.slice(colon + 1).trim();
            if (name && value) declarations.set(name, value);
        }
    };
    const sync = (): void => {
        if (declarations.size === 0) {
            element.removeAttribute('style');
        } else {
            const text = [...declarations].map(([name, value]) => `${name}: ${value};`).join(' ');
            element.setAttribute('style', text);
        }
    };
    const reload = (): void => {
        parse(element.getAttribute('style') || '');
    };
    parse(element.getAttribute('style') || '');
    const api: any = {
        get cssText(): string {
            return [...declarations].map(([name, value]) => `${name}: ${value};`).join(' ');
        },
        set cssText(value: any) {
            parse(String(value ?? ''));
            sync();
        },
        getPropertyValue(name: string): string {
            return declarations.get(toKebabCase(String(name))) ?? '';
        },
        getPropertyPriority(_name: string): string {
            return '';
        },
        setProperty(name: string, value: any, _priority?: string): void {
            const key = toKebabCase(String(name));
            if (value === null || value === undefined || String(value) === '') declarations.delete(key);
            else declarations.set(key, String(value));
            sync();
        },
        removeProperty(name: string): string {
            const key = toKebabCase(String(name));
            const previous = declarations.get(key) ?? '';
            declarations.delete(key);
            sync();
            return previous;
        },
        get length(): number {
            return declarations.size;
        },
        item(index: number): string {
            return [...declarations.keys()][index] ?? '';
        },
    };
    const proxy = new Proxy(api, {
        get(target, property) {
            if (typeof property === 'symbol') return Reflect.get(target, property);
            if (property in target) return Reflect.get(target, property);
            return declarations.get(toKebabCase(String(property))) ?? '';
        },
        set(target, property, value) {
            if (property === 'cssText') {
                parse(String(value ?? ''));
                sync();
                return true;
            }
            if (property in target) {
                target[property as any] = value;
                return true;
            }
            api.setProperty(String(property), value === null || value === undefined ? '' : value);
            return true;
        },
        has(target, property) {
            if (typeof property === 'string' && declarations.has(toKebabCase(property))) return true;
            return property in target;
        },
        ownKeys() {
            return [...declarations.keys()];
        },
        getOwnPropertyDescriptor() {
            return { configurable: true, enumerable: true, value: '' };
        },
    });
    return { proxy, reload };
}

function createDataset(element: MiniElement): any {
    const toAttribute = (property: string): string =>
        'data-' + String(property).replace(/[A-Z]/g, (char) => '-' + char.toLowerCase());
    const toProperty = (attribute: string): string =>
        attribute.slice(5).replace(/-([a-z])/g, (_match, char: string) => char.toUpperCase());
    return new Proxy(
        {},
        {
            get(_target, property) {
                if (typeof property !== 'string') return undefined;
                const value = element.getAttribute(toAttribute(property));
                return value === null ? undefined : value;
            },
            set(_target, property, value) {
                element.setAttribute(toAttribute(String(property)), String(value));
                return true;
            },
            deleteProperty(_target, property) {
                element.removeAttribute(toAttribute(String(property)));
                return true;
            },
            has(_target, property) {
                return typeof property === 'string' && element.hasAttribute(toAttribute(property));
            },
            ownKeys() {
                return element
                    .getAttributeNames()
                    .filter((name) => name.toLowerCase().startsWith('data-'))
                    .map(toProperty);
            },
            getOwnPropertyDescriptor(_target, property) {
                if (typeof property !== 'string' || !element.hasAttribute(toAttribute(property))) {
                    return undefined;
                }
                return {
                    configurable: true,
                    enumerable: true,
                    value: element.getAttribute(toAttribute(property)),
                };
            },
        },
    );
}

class MiniShadowRoot extends MiniDocumentFragment {
    host: any;
    mode: 'open' | 'closed';

    constructor(host: any, mode: 'open' | 'closed') {
        super();
        this.host = host;
        this.mode = mode;
        this.ownerDocument = host?.ownerDocument;
    }
}

class MiniElement extends MiniNode {
    namespaceURI: string = HTML_NS;
    localName = '';
    content: MiniDocumentFragment | null = null;
    _attrs: Map<string, string> = new Map();
    _classList: any = null;
    _style: { proxy: any; reload: () => void } | null = null;
    _dataset: any = null;
    _value: string | null = null;
    _shadowRoot: any = null;
    _shadowMode: 'open' | 'closed' = 'open';

    constructor(ownerDocument: any = null, namespaceURI: string | null = null, localName = '') {
        super(ELEMENT_NODE, '');
        this._initElement(ownerDocument, namespaceURI, localName);
    }

    _initElement(ownerDocument: any, namespaceURI: string | null, localName: string): void {
        const ns = namespaceURI || HTML_NS;
        const qualified = localName === null || localName === undefined ? '' : String(localName);
        const normalized = ns === HTML_NS ? qualified.toLowerCase() : qualified;
        this.ownerDocument = ownerDocument;
        this.namespaceURI = ns;
        this.localName = normalized;
        this.nodeName = ns === HTML_NS ? normalized.toUpperCase() : normalized;
        if (this._shadowRoot) this._shadowRoot.ownerDocument = ownerDocument;
        if (ns === HTML_NS && normalized === 'template') {
            const fragment = new MiniDocumentFragment();
            fragment.ownerDocument = ownerDocument;
            this.content = fragment;
        }
    }

    get tagName(): string {
        return this.namespaceURI === HTML_NS ? this.localName.toUpperCase() : this.localName;
    }

    attachShadow(init: any = {}): any {
        if (this._shadowRoot) throw new Error('Shadow root already attached');
        this._shadowMode = init?.mode === 'closed' ? 'closed' : 'open';
        this._shadowRoot = new MiniShadowRoot(this, this._shadowMode);
        return this._shadowRoot;
    }

    get shadowRoot(): any {
        return this._shadowRoot && this._shadowMode === 'open' ? this._shadowRoot : null;
    }

    get id(): string {
        return this.getAttribute('id') || '';
    }

    set id(value: any) {
        this.setAttribute('id', value === null || value === undefined ? '' : String(value));
    }

    get className(): string {
        return this.getAttribute('class') || '';
    }

    set className(value: any) {
        this.setAttribute('class', value === null || value === undefined ? '' : String(value));
    }

    get classList(): any {
        if (!this._classList) this._classList = createClassList(this);
        return this._classList;
    }

    get style(): any {
        if (!this._style) this._style = createStyleDeclaration(this);
        return this._style.proxy;
    }

    set style(value: any) {
        const controller = this._style || createStyleDeclaration(this);
        this._style = controller;
        if (typeof value === 'string') {
            controller.proxy.cssText = value;
        } else if (value && typeof value === 'object') {
            for (const key of Object.keys(value)) controller.proxy[key] = value[key];
        }
    }

    get dataset(): any {
        if (!this._dataset) this._dataset = createDataset(this);
        return this._dataset;
    }

    get title(): string {
        return this.getAttribute('title') || '';
    }

    set title(value: any) {
        this.setAttribute('title', value === null || value === undefined ? '' : String(value));
    }

    get name(): string {
        return this.getAttribute('name') || '';
    }

    set name(value: any) {
        this.setAttribute('name', value === null || value === undefined ? '' : String(value));
    }

    get type(): string {
        const attribute = this.getAttribute('type');
        if (attribute !== null) return attribute;
        return this.localName === 'input' ? 'text' : '';
    }

    set type(value: any) {
        this.setAttribute('type', value === null || value === undefined ? '' : String(value));
    }

    get href(): string {
        return this.getAttribute('href') || '';
    }

    set href(value: any) {
        this.setAttribute('href', value === null || value === undefined ? '' : String(value));
    }

    get src(): string {
        return this.getAttribute('src') || '';
    }

    set src(value: any) {
        this.setAttribute('src', value === null || value === undefined ? '' : String(value));
    }

    get placeholder(): string {
        return this.getAttribute('placeholder') || '';
    }

    set placeholder(value: any) {
        this.setAttribute('placeholder', value === null || value === undefined ? '' : String(value));
    }

    get alt(): string {
        return this.getAttribute('alt') || '';
    }

    set alt(value: any) {
        this.setAttribute('alt', value === null || value === undefined ? '' : String(value));
    }

    get value(): string {
        if (this._value !== null) return this._value;
        return this.getAttribute('value') || '';
    }

    set value(value: any) {
        this._value = value === null || value === undefined ? '' : String(value);
    }

    get checked(): boolean {
        return this.hasAttribute('checked');
    }

    set checked(value: any) {
        if (value) this.setAttribute('checked', '');
        else this.removeAttribute('checked');
    }

    get selected(): boolean {
        return this.hasAttribute('selected');
    }

    set selected(value: any) {
        if (value) this.setAttribute('selected', '');
        else this.removeAttribute('selected');
    }

    get disabled(): boolean {
        return this.hasAttribute('disabled');
    }

    set disabled(value: any) {
        if (value) this.setAttribute('disabled', '');
        else this.removeAttribute('disabled');
    }

    get hidden(): boolean {
        return this.hasAttribute('hidden');
    }

    set hidden(value: any) {
        if (value) this.setAttribute('hidden', '');
        else this.removeAttribute('hidden');
    }

    get children(): any[] {
        return this.childNodes.filter((child) => child.nodeType === ELEMENT_NODE);
    }

    get childElementCount(): number {
        return this.children.length;
    }

    get firstElementChild(): any {
        return this.childNodes.find((child) => child.nodeType === ELEMENT_NODE) || null;
    }

    get lastElementChild(): any {
        for (let index = this.childNodes.length - 1; index >= 0; index--) {
            if (this.childNodes[index].nodeType === ELEMENT_NODE) return this.childNodes[index];
        }
        return null;
    }

    get previousElementSibling(): any {
        let sibling = this.previousSibling;
        while (sibling && sibling.nodeType !== ELEMENT_NODE) sibling = sibling.previousSibling;
        return sibling || null;
    }

    get nextElementSibling(): any {
        let sibling = this.nextSibling;
        while (sibling && sibling.nodeType !== ELEMENT_NODE) sibling = sibling.nextSibling;
        return sibling || null;
    }

    get attributes(): any[] {
        return [...this._attrs].map(([name, value]) => ({ name, value, nodeName: name, nodeValue: value }));
    }

    setAttribute(name: string, value: any): void {
        const key = normalizeAttributeName(this, name);
        const text = value === null || value === undefined ? '' : String(value);
        const oldValue = this._attrs.has(key) ? (this._attrs.get(key) as string) : null;
        this._attrs.set(key, text);
        if (key === 'style' && this._style) this._style.reload();
        if (oldValue !== text) {
            const observed: any = (this.constructor as any)?.observedAttributes;
            if (Array.isArray(observed) && observed.some((item) => String(item).toLowerCase() === key)) {
                if (typeof (this as any).attributeChangedCallback === 'function') {
                    try {
                        (this as any).attributeChangedCallback(key, oldValue, text);
                    } catch {
                        /* custom element errors must not break DOM writes */
                    }
                }
            }
            notifyDomMutation(this, 'attributes', key);
        }
    }

    setAttributeNS(_namespaceURI: string | null, qualifiedName: string, value: any): void {
        this.setAttribute(qualifiedName, value);
    }

    getAttribute(name: string): string | null {
        const key = normalizeAttributeName(this, name);
        return this._attrs.has(key) ? (this._attrs.get(key) as string) : null;
    }

    getAttributeNS(_namespaceURI: string | null, localName: string): string | null {
        return this.getAttribute(localName);
    }

    hasAttribute(name: string): boolean {
        return this._attrs.has(normalizeAttributeName(this, name));
    }

    hasAttributes(): boolean {
        return this._attrs.size > 0;
    }

    removeAttribute(name: string): void {
        const key = normalizeAttributeName(this, name);
        const oldValue = this._attrs.has(key) ? (this._attrs.get(key) as string) : null;
        this._attrs.delete(key);
        if (key === 'style' && this._style) this._style.reload();
        if (oldValue !== null) {
            const observed: any = (this.constructor as any)?.observedAttributes;
            if (Array.isArray(observed) && observed.some((item) => String(item).toLowerCase() === key)) {
                if (typeof (this as any).attributeChangedCallback === 'function') {
                    try {
                        (this as any).attributeChangedCallback(key, oldValue, null);
                    } catch {
                        /* custom element errors must not break DOM writes */
                    }
                }
            }
            notifyDomMutation(this, 'attributes', key);
        }
    }

    toggleAttribute(name: string, force?: boolean): boolean {
        const present = this.hasAttribute(name);
        const want = force === undefined ? !present : Boolean(force);
        if (want) this.setAttribute(name, '');
        else this.removeAttribute(name);
        return want;
    }

    getAttributeNames(): string[] {
        return [...this._attrs.keys()];
    }

    get innerHTML(): string {
        const source = this.content || this;
        return serializeChildren(source);
    }

    set innerHTML(value: any) {
        const target = this.content || this;
        for (const child of target.childNodes.slice()) target.removeChild(child);
        parseHtmlFragment(String(value ?? ''), this.ownerDocument, target);
    }

    get outerHTML(): string {
        return serializeNode(this);
    }

    get innerText(): string {
        return this.textContent;
    }

    set innerText(value: any) {
        this.textContent = value;
    }

    click(): void {
        this.dispatchEvent({ type: 'click', bubbles: true });
    }

    focus(): void {
        /* headless SSR DOM has no focus state */
    }

    blur(): void {
        /* headless SSR DOM has no focus state */
    }

    scrollIntoView(): void {
        /* headless SSR DOM has no layout */
    }

    matches(selector: string): boolean {
        return matchesSelectorList(this, selector);
    }

    closest(selector: string): any {
        let current: any = this;
        while (current && current.nodeType === ELEMENT_NODE) {
            if (matchesSelectorList(current, selector)) return current;
            current = current.parentNode;
        }
        return null;
    }

    querySelector(selector: string): any {
        return querySelectorIn(this, selector);
    }

    querySelectorAll(selector: string): any[] {
        return querySelectorAllIn(this, selector);
    }

    getElementsByTagName(tagName: string): any[] {
        const lower = String(tagName).toLowerCase();
        const out: any[] = [];
        walkElements(this, (element) => {
            if (lower === '*' || element.localName.toLowerCase() === lower) out.push(element);
        });
        return out;
    }

    getElementsByClassName(names: string): any[] {
        const wanted = String(names).split(/\s+/).filter(Boolean);
        if (wanted.length === 0) return [];
        const out: any[] = [];
        walkElements(this, (element) => {
            const classes = (element.getAttribute('class') || '').split(/\s+/).filter(Boolean);
            if (wanted.every((token) => classes.includes(token))) out.push(element);
        });
        return out;
    }

    cloneNode(deep = false): MiniElement {
        const clone = new MiniElement(this.ownerDocument, this.namespaceURI, this.localName);
        for (const [name, value] of this._attrs) clone._attrs.set(name, value);
        if (this.content) clone.content = this.content.cloneNode(true) as MiniDocumentFragment;
        if (deep) {
            for (const child of this.childNodes) clone.appendChild(child.cloneNode(true));
        }
        if (this._value !== null) clone._value = this._value;
        return clone;
    }
}

function serializeAttributes(element: MiniElement): string {
    let out = '';
    for (const [name, value] of element._attrs) {
        out += ` ${name}="${escapeHtmlAttribute(value)}"`;
    }
    return out;
}

function serializeChildren(node: any): string {
    let out = '';
    for (const child of node.childNodes) out += serializeNode(child);
    return out;
}

function serializeNode(node: any): string {
    if (!node) return '';
    if (node.nodeType === TEXT_NODE) return escapeHtmlText(node.data);
    if (node.nodeType === COMMENT_NODE) return `<!--${node.data}-->`;
    if (node.nodeType === DOCUMENT_FRAGMENT_NODE) return serializeChildren(node);
    if (node.nodeType === ELEMENT_NODE) {
        const tag = node.namespaceURI === HTML_NS ? node.localName : node.localName;
        const attrs = serializeAttributes(node);
        const content = node.content ? node.content : node;
        if (node.namespaceURI === HTML_NS && VOID_TAGS.has(node.localName)) {
            return `<${tag}${attrs}>`;
        }
        if (node.namespaceURI === HTML_NS && RAW_TEXT_TAGS.has(node.localName)) {
            return `<${tag}${attrs}>${serializeChildren(content)}</${tag}>`;
        }
        return `<${tag}${attrs}>${serializeChildren(content)}</${tag}>`;
    }
    return '';
}

function parseHtmlFragment(html: string, ownerDocument: any, root: any): void {
    const source = String(html ?? '');
    const length = source.length;
    const stack: Array<{ container: any; tagName: string; namespace: string }> = [
        { container: root, tagName: '', namespace: root.namespaceURI || HTML_NS },
    ];
    const append = (node: any): void => {
        const top = stack[stack.length - 1].container;
        node.parentNode = top;
        node.ownerDocument = ownerDocument;
        top.childNodes.push(node);
    };
    let index = 0;
    while (index < length) {
        const lt = source.indexOf('<', index);
        if (lt < 0) {
            const text = decodeHtmlEntities(source.slice(index));
            if (text) append(new MiniTextNode(text));
            break;
        }
        if (lt > index) {
            const text = decodeHtmlEntities(source.slice(index, lt));
            if (text) append(new MiniTextNode(text));
        }
        if (source.startsWith('<!--', lt)) {
            const end = source.indexOf('-->', lt + 4);
            const data = end < 0 ? source.slice(lt + 4) : source.slice(lt + 4, end);
            append(new MiniCommentNode(data));
            index = end < 0 ? length : end + 3;
            continue;
        }
        if (source.startsWith('<!', lt)) {
            const end = source.indexOf('>', lt);
            index = end < 0 ? length : end + 1;
            continue;
        }
        if (source.startsWith('</', lt)) {
            const end = source.indexOf('>', lt);
            const name = source.slice(lt + 2, end < 0 ? length : end).trim().toLowerCase();
            index = end < 0 ? length : end + 1;
            for (let depth = stack.length - 1; depth >= 1; depth--) {
                if (stack[depth].tagName === name) {
                    stack.length = depth;
                    break;
                }
            }
            continue;
        }
        const tagMatch = /^<([a-zA-Z][^\s/>]*)/.exec(source.slice(lt));
        if (!tagMatch) {
            append(new MiniTextNode('<'));
            index = lt + 1;
            continue;
        }
        const rawTagName = tagMatch[1];
        const tagName = rawTagName.toLowerCase();
        const parentNamespace = stack[stack.length - 1].namespace;
        const namespace =
            parentNamespace !== HTML_NS
                ? parentNamespace
                : tagName === 'svg'
                  ? SVG_NS
                  : tagName === 'math'
                    ? MATH_NS
                    : HTML_NS;
        const element =
            namespace === HTML_NS
                ? ownerDocument.createElement(tagName)
                : ownerDocument.createElementNS(namespace, rawTagName);
        let pos = lt + 1 + tagMatch[1].length;
        let selfClosing = false;
        while (pos < length) {
            while (pos < length && /\s/.test(source[pos])) pos++;
            if (pos >= length) break;
            const current = source[pos];
            if (current === '>') {
                pos++;
                break;
            }
            if (current === '/') {
                if (source[pos + 1] === '>') {
                    selfClosing = true;
                    pos += 2;
                    break;
                }
                pos++;
                continue;
            }
            const nameStart = pos;
            while (pos < length && !/[\s=/>]/.test(source[pos])) pos++;
            const rawName = source.slice(nameStart, pos);
            const name = namespace === HTML_NS ? rawName.toLowerCase() : rawName;
            while (pos < length && /\s/.test(source[pos])) pos++;
            let value = '';
            if (source[pos] === '=') {
                pos++;
                while (pos < length && /\s/.test(source[pos])) pos++;
                if (source[pos] === '"' || source[pos] === "'") {
                    const quote = source[pos];
                    pos++;
                    const valueStart = pos;
                    const close = source.indexOf(quote, pos);
                    if (close < 0) {
                        value = source.slice(valueStart);
                        pos = length;
                    } else {
                        value = source.slice(valueStart, close);
                        pos = close + 1;
                    }
                } else {
                    const valueStart = pos;
                    while (pos < length && !/[\s>]/.test(source[pos])) pos++;
                    value = source.slice(valueStart, pos);
                }
                value = decodeHtmlEntities(value);
            }
            if (name) element.setAttribute(name, value);
        }
        append(element);
        index = pos;
        if (namespace === HTML_NS && (tagName === 'script' || tagName === 'style')) {
            const closeTag = '</' + tagName;
            const closeIndex = source.toLowerCase().indexOf(closeTag, index);
            const rawText = closeIndex < 0 ? source.slice(index) : source.slice(index, closeIndex);
            if (rawText) {
                const textNode = new MiniTextNode(rawText);
                textNode.parentNode = element;
                textNode.ownerDocument = ownerDocument;
                element.childNodes.push(textNode);
            }
            if (closeIndex < 0) {
                index = length;
            } else {
                const gt = source.indexOf('>', closeIndex);
                index = gt < 0 ? length : gt + 1;
            }
            continue;
        }
        if (!selfClosing && !(element.namespaceURI === HTML_NS && VOID_TAGS.has(tagName))) {
            stack.push({ container: element.content || element, tagName, namespace: element.namespaceURI });
        }
    }
}

function walkElements(root: any, visit: (element: MiniElement) => void): void {
    const visitChildren = (node: any): void => {
        for (const child of node.childNodes) {
            if (child.nodeType === ELEMENT_NODE) {
                visit(child);
                visitChildren(child.content ? { childNodes: child.content.childNodes } : child);
            }
        }
    };
    visitChildren(root);
}

function findElementById(root: any, id: string): any {
    const wanted = String(id);
    let found: any = null;
    walkElements(root, (element) => {
        if (!found && element.getAttribute('id') === wanted) found = element;
    });
    return found;
}

interface AttributeSelector {
    name: string;
    operator: string;
    value: string;
}

interface CompoundSelector {
    tag: string | null;
    id: string | null;
    classes: string[];
    attributes: AttributeSelector[];
    pseudos: string[];
}

interface ComplexSelector {
    parts: Array<{ combinator: string | null; compound: CompoundSelector }>;
}

function splitTopLevel(selector: string, separator: string): string[] {
    const out: string[] = [];
    let depth = 0;
    let quote = '';
    let start = 0;
    for (let index = 0; index < selector.length; index++) {
        const char = selector[index];
        if (quote) {
            if (char === quote) quote = '';
            continue;
        }
        if (char === '"' || char === "'") {
            quote = char;
            continue;
        }
        if (char === '[' || char === '(') depth++;
        else if (char === ']' || char === ')') depth = Math.max(0, depth - 1);
        else if (depth === 0 && char === separator) {
            out.push(selector.slice(start, index));
            start = index + 1;
        }
    }
    out.push(selector.slice(start));
    return out;
}

function parseCompound(raw: string): CompoundSelector | null {
    const compound: CompoundSelector = {
        tag: null,
        id: null,
        classes: [],
        attributes: [],
        pseudos: [],
    };
    let index = 0;
    const text = raw.trim();
    if (!text) return null;
    while (index < text.length) {
        const char = text[index];
        if (char === '*') {
            compound.tag = '*';
            index++;
        } else if (char === '#') {
            index++;
            const start = index;
            while (index < text.length && !/[.#[:]/.test(text[index])) index++;
            compound.id = text.slice(start, index);
        } else if (char === '.') {
            index++;
            const start = index;
            while (index < text.length && !/[.#[:]/.test(text[index])) index++;
            const name = text.slice(start, index);
            if (!name) return null;
            compound.classes.push(name);
        } else if (char === '[') {
            const end = text.indexOf(']', index);
            if (end < 0) return null;
            const body = text.slice(index + 1, end).trim();
            index = end + 1;
            const match = /^([^\s~|^$*=]+)\s*(?:([~|^$*]?=)\s*(?:"([^"]*)"|'([^']*)'|([^\]]*)))?$/.exec(
                body,
            );
            if (!match) return null;
            compound.attributes.push({
                name: match[1].toLowerCase(),
                operator: match[2] || '',
                value: (match[3] ?? match[4] ?? match[5] ?? '').trim(),
            });
        } else if (char === ':') {
            index++;
            if (text[index] === ':') index++;
            const start = index;
            let depth = 0;
            while (index < text.length) {
                if (text[index] === '(') depth++;
                else if (text[index] === ')') depth = Math.max(0, depth - 1);
                else if (depth === 0 && /[.#[:\s>+~]/.test(text[index])) break;
                index++;
            }
            compound.pseudos.push(text.slice(start, index).toLowerCase());
        } else if (/[a-zA-Z_-]/.test(char)) {
            const start = index;
            while (index < text.length && !/[.#[:>+~\s*]/.test(text[index])) index++;
            compound.tag = text.slice(start, index).toLowerCase();
        } else {
            return null;
        }
    }
    if (!compound.tag && !compound.id && compound.classes.length === 0 && compound.attributes.length === 0 && compound.pseudos.length === 0) {
        return null;
    }
    return compound;
}

function parseComplexSelector(raw: string): ComplexSelector | null {
    const parts: Array<{ combinator: string | null; compound: CompoundSelector }> = [];
    let index = 0;
    const text = raw.trim();
    if (!text) return null;
    let combinator: string | null = null;
    while (index < text.length) {
        while (index < text.length && /\s/.test(text[index])) index++;
        if (index >= text.length) break;
        if (text[index] === '>' || text[index] === '+' || text[index] === '~') {
            combinator = text[index];
            index++;
            while (index < text.length && /\s/.test(text[index])) index++;
            if (index >= text.length) return null;
        }
        const start = index;
        let depth = 0;
        let quote = '';
        while (index < text.length) {
            const char = text[index];
            if (quote) {
                if (char === quote) quote = '';
                index++;
                continue;
            }
            if (char === '"' || char === "'") {
                quote = char;
            } else if (char === '[' || char === '(') {
                depth++;
            } else if (char === ']' || char === ')') {
                depth = Math.max(0, depth - 1);
            } else if (depth === 0 && /[\s>+~]/.test(char)) {
                break;
            }
            index++;
        }
        const compound = parseCompound(text.slice(start, index));
        if (!compound) return null;
        parts.push({ combinator: parts.length === 0 ? null : combinator || ' ', compound });
        combinator = null;
        while (index < text.length && /\s/.test(text[index])) index++;
        if (index < text.length && !/[>+~]/.test(text[index])) {
            combinator = ' ';
        }
    }
    return parts.length > 0 ? { parts } : null;
}

function parseSelectorList(selector: string): ComplexSelector[] {
    const out: ComplexSelector[] = [];
    for (const part of splitTopLevel(String(selector ?? ''), ',')) {
        const parsed = parseComplexSelector(part);
        if (parsed) out.push(parsed);
    }
    return out;
}

function matchCompound(element: any, compound: CompoundSelector): boolean {
    if (element.nodeType !== ELEMENT_NODE) return false;
    if (compound.tag && compound.tag !== '*' && element.localName.toLowerCase() !== compound.tag) return false;
    if (compound.id !== null && element.getAttribute('id') !== compound.id) return false;
    for (const className of compound.classes) {
        if (!element.classList.contains(className)) return false;
    }
    for (const attribute of compound.attributes) {
        const value = element.getAttribute(attribute.name);
        if (value === null) return false;
        if (!attribute.operator) continue;
        const expected = attribute.value;
        switch (attribute.operator) {
            case '=':
                if (value !== expected) return false;
                break;
            case '~=':
                if (!value.split(/\s+/).includes(expected)) return false;
                break;
            case '|=':
                if (value !== expected && !value.startsWith(expected + '-')) return false;
                break;
            case '^=':
                if (!expected || !value.startsWith(expected)) return false;
                break;
            case '$=':
                if (!expected || !value.endsWith(expected)) return false;
                break;
            case '*=':
                if (!expected || !value.includes(expected)) return false;
                break;
            default:
                return false;
        }
    }
    for (const pseudo of compound.pseudos) {
        if (pseudo === 'root') {
            if (element.parentElement) return false;
        } else if (pseudo === 'first-child') {
            if (element.previousElementSibling) return false;
        } else if (pseudo === 'last-child') {
            if (element.nextElementSibling) return false;
        } else if (pseudo === 'only-child') {
            if (element.previousElementSibling || element.nextElementSibling) return false;
        } else if (pseudo === 'empty') {
            if (element.childNodes.length > 0) return false;
        } else if (pseudo === 'scope') {
            /* handled by caller */
        } else {
            return false;
        }
    }
    return true;
}

function matchesComplex(element: any, complex: ComplexSelector, index: number, scope: any): boolean {
    const part = complex.parts[index];
    if (!matchCompound(element, part.compound)) return false;
    if (index === 0) return true;
    const combinator = part.combinator;
    if (combinator === '>') {
        const parent = element.parentElement;
        return Boolean(parent) && matchesComplex(parent, complex, index - 1, scope);
    }
    if (combinator === '+') {
        const previous = element.previousElementSibling;
        return Boolean(previous) && matchesComplex(previous, complex, index - 1, scope);
    }
    if (combinator === '~') {
        let previous = element.previousElementSibling;
        while (previous) {
            if (matchesComplex(previous, complex, index - 1, scope)) return true;
            previous = previous.previousElementSibling;
        }
        return false;
    }
    let ancestor = element.parentElement;
    while (ancestor) {
        if (matchesComplex(ancestor, complex, index - 1, scope)) return true;
        ancestor = ancestor.parentElement;
    }
    return false;
}

function matchesSelectorList(element: any, selector: string): boolean {
    for (const complex of parseSelectorList(selector)) {
        if (matchesComplex(element, complex, complex.parts.length - 1, element)) return true;
    }
    return false;
}

function querySelectorAllIn(root: any, selector: string): any[] {
    const list = parseSelectorList(selector);
    if (list.length === 0) return [];
    const out: any[] = [];
    walkElements(root, (element) => {
        for (const complex of list) {
            if (matchesComplex(element, complex, complex.parts.length - 1, root)) {
                out.push(element);
                break;
            }
        }
    });
    return out;
}

function querySelectorIn(root: any, selector: string): any {
    const list = parseSelectorList(selector);
    if (list.length === 0) return null;
    let found: any = null;
    walkElements(root, (element) => {
        if (found) return;
        for (const complex of list) {
            if (matchesComplex(element, complex, complex.parts.length - 1, root)) {
                found = element;
                return;
            }
        }
    });
    return found;
}

class MiniDocument extends MiniNode {
    documentElement: any;
    head: any;
    body: any;
    _customElements: Map<string, any> = new Map();

    constructor() {
        super(DOCUMENT_NODE, '#document');
        this.ownerDocument = null;
        this._customElements = new Map();
        const html = new MiniElement(this, HTML_NS, 'html');
        const head = new MiniElement(this, HTML_NS, 'head');
        const body = new MiniElement(this, HTML_NS, 'body');
        html.parentNode = this;
        head.parentNode = html;
        body.parentNode = html;
        html.childNodes.push(head, body);
        this.childNodes.push(html);
        this.documentElement = html;
        this.head = head;
        this.body = body;
    }

    get textContent(): any {
        return null;
    }

    set textContent(_value: any) {
        /* documents have no text content */
    }

    get defaultView(): any {
        return null;
    }

    get implementation(): any {
        return { createHTMLDocument: () => createSsrDocument() };
    }

    get documentURI(): string {
        return 'about:blank';
    }

    get URL(): string {
        return 'about:blank';
    }

    createElement(tagName: string): MiniElement {
        const lower = String(tagName).toLowerCase();
        const custom = this._customElements.get(lower);
        if (typeof custom === 'function') {
            let element: any = null;
            try {
                element = new custom();
            } catch {
                element = null;
            }
            if (element && element.nodeType === ELEMENT_NODE) {
                if (!element.localName) element._initElement(this, HTML_NS, lower);
                else {
                    element.ownerDocument = this;
                    element.namespaceURI = HTML_NS;
                    element.localName = lower;
                    element.nodeName = lower.toUpperCase();
                }
                if (element._shadowRoot) element._shadowRoot.ownerDocument = this;
                return element;
            }
        }
        return new MiniElement(this, HTML_NS, lower);
    }

    createElementNS(namespaceURI: string | null, qualifiedName: string): MiniElement {
        const ns = namespaceURI || HTML_NS;
        const name = ns === HTML_NS ? String(qualifiedName).toLowerCase() : String(qualifiedName);
        if (ns === HTML_NS) {
            const custom = this._customElements.get(name);
            if (typeof custom === 'function') {
                try {
                    const element: any = new custom();
                    if (element && element.nodeType === ELEMENT_NODE) {
                        if (!element.localName) element._initElement(this, HTML_NS, name);
                        else {
                            element.ownerDocument = this;
                            element.namespaceURI = HTML_NS;
                            element.localName = name;
                            element.nodeName = name.toUpperCase();
                        }
                        if (element._shadowRoot) element._shadowRoot.ownerDocument = this;
                        return element;
                    }
                } catch {
                    /* fall through to a plain element */
                }
            }
        }
        return new MiniElement(this, ns, String(qualifiedName));
    }

    createTextNode(data: any): MiniTextNode {
        const node = new MiniTextNode(data === null || data === undefined ? '' : String(data));
        node.ownerDocument = this;
        return node;
    }

    createComment(data: any): MiniCommentNode {
        const node = new MiniCommentNode(data === null || data === undefined ? '' : String(data));
        node.ownerDocument = this;
        return node;
    }

    createDocumentFragment(): MiniDocumentFragment {
        const fragment = new MiniDocumentFragment();
        fragment.ownerDocument = this;
        return fragment;
    }

    importNode(node: any, deep = false): any {
        const clone = node.cloneNode(deep);
        relinkOwnerDocument(clone, this);
        return clone;
    }

    adoptNode(node: any): any {
        if (node && node.parentNode) node.parentNode.removeChild(node);
        relinkOwnerDocument(node, this);
        return node;
    }

    querySelector(selector: string): any {
        return querySelectorIn(this.documentElement, selector);
    }

    querySelectorAll(selector: string): any[] {
        return querySelectorAllIn(this.documentElement, selector);
    }

    getElementById(id: string): any {
        return findElementById(this.documentElement, id);
    }

    getElementsByTagName(tagName: string): any[] {
        return this.documentElement.getElementsByTagName(tagName);
    }

    getElementsByClassName(names: string): any[] {
        return this.documentElement.getElementsByClassName(names);
    }

    cloneNode(): MiniDocument {
        return createSsrDocument();
    }
}

function relinkOwnerDocument(node: any, ownerDocument: any): void {
    if (!node) return;
    node.ownerDocument = ownerDocument;
    for (const child of node.childNodes || []) relinkOwnerDocument(child, ownerDocument);
    if (node.content) relinkOwnerDocument(node.content, ownerDocument);
}

class MiniEvent {
    type: string;
    bubbles: boolean;
    cancelable: boolean;
    detail: any;
    defaultPrevented = false;
    target: any = null;
    currentTarget: any = null;
    _stopped = false;

    constructor(type: string, init: any = {}) {
        this.type = String(type);
        this.bubbles = Boolean(init?.bubbles);
        this.cancelable = Boolean(init?.cancelable);
        this.detail = init?.detail;
    }

    stopPropagation(): void {
        this._stopped = true;
    }

    preventDefault(): void {
        this.defaultPrevented = true;
    }
}

/** Creates a fresh detached SSR document with `<html><head/><body/></html>`. */
export function createSsrDocument(): any {
    return new MiniDocument();
}

/**
 * Minimal `window`-shaped host bound to `document` for headless test hosts.
 * It deliberately exposes no browser `location`/layout so host code that reads
 * `typeof window` still sees a headless DOM environment.
 */
export function createSsrWindow(document: any): any {
    const registry: Map<string, any> =
        document && document._customElements instanceof Map ? document._customElements : new Map();
    if (document && !(document._customElements instanceof Map)) document._customElements = registry;
    const customElements = {
        define(name: string, constructor: any): void {
            const key = String(name).toLowerCase();
            registry.set(key, constructor);
        },
        get(name: string): any {
            return registry.get(String(name).toLowerCase());
        },
        whenDefined(name: string): Promise<any> {
            return Promise.resolve(registry.get(String(name).toLowerCase()));
        },
        upgrade(_root: any): void {
            /* existing elements are created through document.createElement */
        },
    };
    const window: any = {
        document,
        HTMLElement: MiniElement,
        Element: MiniElement,
        Node: MiniNode,
        DocumentFragment: MiniDocumentFragment,
        Text: MiniTextNode,
        Comment: MiniCommentNode,
        Document: MiniDocument,
        Event: MiniEvent,
        CustomEvent: MiniEvent,
        MutationObserver: MiniMutationObserver,
        customElements,
        setTimeout: (...args: any[]) => (globalThis as any).setTimeout?.(...args),
        clearTimeout: (...args: any[]) => (globalThis as any).clearTimeout?.(...args),
        queueMicrotask: (callback: Function) => (globalThis as any).queueMicrotask?.(callback),
        addEventListener() {},
        removeEventListener() {},
        dispatchEvent() {
            return true;
        },
    };
    window.window = window;
    window.self = window;
    return window;
}

/** Exposed for callers that need the namespace constants when building foreign nodes. */
export const SSR_DOM_NAMESPACES = { HTML: HTML_NS, SVG: SVG_NS };
