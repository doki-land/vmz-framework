/**
 * Node-only SSR document factory installer.
 *
 * `node:module` / `node:path` are imported statically only here, so browser
 * graphs stay free of `node:` specifiers, and old Node releases without
 * `process.getBuiltinModule` still get a working SSR document.
 */

import { createRequire } from 'node:module';
import path from 'node:path';
import { setSsrDocumentFactory } from './document.js';

type ParseHtml = (html: string) => { document: any };

let cachedParseHtml: ParseHtml | null = null;

function resolveParseHtml(): ParseHtml {
    if (cachedParseHtml) return cachedParseHtml;
    const bases: string[] = [import.meta.url];
    if (typeof process.cwd === 'function') bases.push(path.join(process.cwd(), 'package.json'));
    const errors: string[] = [];
    for (const base of bases) {
        let req: ReturnType<typeof createRequire>;
        try {
            req = createRequire(base);
        } catch (e) {
            errors.push(`${base}: createRequire failed: ${e && (e as Error).message ? (e as Error).message : e}`);
            continue;
        }
        try {
            cachedParseHtml = (req('linkedom') as { parseHTML: ParseHtml }).parseHTML;
            return cachedParseHtml;
        } catch (e) {
            errors.push(`${base} ??linkedom: ${e && (e as Error).message ? (e as Error).message : e}`);
        }
        // Walk into @vmz/core's dependency tree (linkedom is declared there).
        for (const coreId of ['@vmz/core', '@vmz/core/dom', '@vmz/core/server']) {
            try {
                const coreEntry = req.resolve(coreId);
                cachedParseHtml = (createRequire(coreEntry)('linkedom') as { parseHTML: ParseHtml }).parseHTML;
                return cachedParseHtml;
            } catch (e) {
                errors.push(`${base} ??${coreId}/linkedom: ${e && (e as Error).message ? (e as Error).message : e}`);
            }
        }
    }
    const detail = errors.length ? `\n${errors.join('\n')}` : '';
    throw new Error(`linkedom unresolved for SSR document${detail}`);
}

let installed = false;

/** Installs the Node SSR document factory; idempotent. */
export function installNodeSsrDocument(): void {
    if (installed) return;
    installed = true;
    setSsrDocumentFactory(() => resolveParseHtml()('<!DOCTYPE html><html><body></body></html>').document);
}
