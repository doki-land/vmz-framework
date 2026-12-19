import { createSsrDocument } from './ssr-dom.js';
import { applyDirectHostBox, directHostBoxStyleAttr } from '../browser/direct-host-box.js';
import {
    applyDomAttr,
    applyPreservedState,
    BOOLEAN_HTML_ATTRS,
    createInstance,
    destroy,
    directApi,
    eventPropHandlerName,
    findOwnedDefaultSlot,
    getRegisteredComponent,
    hasMeaningfulChild,
    isEventEntryStrategy,
    mergeClassParts,
    mergeStyleParts,
    mount,
    noteDomCreate,
    resolveComponent,
    runDirectCreate,
    scheduleClientOn,
    settlePendingChildMounts,
    snapshotInstanceState,
    stripFns,
} from '../browser/dom-core.js';
import { createUnknownComponentElement, markUnknownComponentHost, serializeUnknownComponentNode } from '../browser/unknown-component.js';

export let _ssrDocumentLastError = null;

/** @type {(() => any) | null} */
let injectedDocumentFactory = null;

/**
 * Node-only entry points register their document factory here
 * (`ssr/document-node.ts`). Keeps `node:*` imports out of browser graphs and
 * works on Node releases without `process.getBuiltinModule`.
 * @param {() => any} factory
 */
export function setSsrDocumentFactory(factory) {
    injectedDocumentFactory = typeof factory === 'function' ? factory : null;
}

export function ensureSsrDocument() {
    if (typeof globalThis.document !== 'undefined' && typeof globalThis.document.createElement === 'function') {
        return true;
    }
    const proc = globalThis.process;
    if (!proc?.versions?.node) {
        _ssrDocumentLastError = new Error('vmz:dom SSR document: not running on Node');
        return false;
    }
    try {
        // SSR host contract: expose `document` only. Installing a `window`
        // global would make `typeof window !== "undefined"` true on the server
        // while still having no browser `location`, so client code would take
        // browser branches and diverge from the browser lifecycle.
        const document =
            typeof injectedDocumentFactory === 'function'
                ? injectedDocumentFactory()
                : createSsrDocument();
        if (!document || typeof document.createElement !== 'function') {
            _ssrDocumentLastError = new Error('vmz:dom SSR document: factory returned no document');
            return false;
        }
        globalThis.document = document;
        _ssrDocumentLastError = null;
        return true;
    } catch (err) {
        _ssrDocumentLastError = err instanceof Error ? err : new Error(String(err));
        return false;
    }
}
