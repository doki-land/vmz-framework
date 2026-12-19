/**
 * Node-only SSR document factory installer.
 *
 * `node:module` / `node:path` are no longer needed: the SSR document is built
 * in-tree (`ssr/ssr-dom.ts`) and works on every supported Node release without
 * `process.getBuiltinModule` or a third-party DOM package.
 */

import { setSsrDocumentFactory } from './document.js';
import { createSsrDocument } from './ssr-dom.js';

let installed = false;

/** Installs the Node SSR document factory; idempotent. */
export function installNodeSsrDocument(): void {
    if (installed) return;
    installed = true;
    setSsrDocumentFactory(() => createSsrDocument());
}
