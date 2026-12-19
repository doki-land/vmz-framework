/**
 * Parse an HTML fixture into the in-tree headless document.
 *
 * Replaces linkedom's `parseHTML` for test hosts: returns `{ window, document }`
 * with the fixture's `<body>` contents installed on a fresh SSR document.
 */

import { createSsrDocument, createSsrWindow } from '@vmz/core/ssr-dom';

export function parseHTML(html: string) {
    const document = createSsrDocument();
    const bodyMatch = /<body[^>]*>([\s\S]*?)<\/body>/i.exec(html);
    document.body.innerHTML = bodyMatch ? bodyMatch[1]! : html;
    const window = createSsrWindow(document);
    return { window, document };
}
