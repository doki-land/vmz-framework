/**
 * In-tree Markdown engine for the official Markdown plugin.
 *
 * Implements the CommonMark/GFM subset the VMZ document pipeline authors use:
 * ATX/setext headings with stable ids, fenced/indented code, blockquotes,
 * ordered/unordered and nested lists, GFM tables, thematic breaks, paragraphs;
 * inline code, emphasis/strong/strikethrough, links/images, autolinks, bare
 * URLs (linkify), escapes, entities, hard breaks, and optional raw HTML.
 * Build-time hooks cover fence highlighting, link rewriting and heading
 * self-anchors. No third-party Markdown package is involved.
 */

export type MarkdownEngineOptions = {
    html: boolean;
    linkify: boolean;
    typographer: boolean;
    breaks: boolean;
};

export type MarkdownAnalyzeHooks = {
    highlight?: (code: string, lang: string) => string;
    resolveHref?: (href: string) => string | null | undefined;
    headingAnchor?: (heading: { id: string; text: string; level: number }) => string | null | undefined;
};

export type MarkdownHeading = { level: number; id: string; text: string };
export type MarkdownLink = { href: string; text: string };
export type MarkdownFence = { lang: string; info: string; content: string; lineStart: number; lineEnd: number };
export type MarkdownAnalysis = {
    html: string;
    headings: MarkdownHeading[];
    links: MarkdownLink[];
    fences: MarkdownFence[];
};

export function slugifyMarkdown(text: string): string {
    return (
        String(text || '')
            .trim()
            .toLowerCase()
            .replace(/[^\p{L}\p{N}\s_-]/gu, '')
            .replace(/\s+/g, '-')
            .replace(/-+/g, '-')
            .replace(/^-|-$/g, '') || 'section'
    );
}

function escapeHtml(text: string): string {
    return text.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/"/g, '&quot;');
}

function escapeAttribute(text: string): string {
    return escapeHtml(text).replace(/'/g, '&#39;');
}

interface DocumentContext {
    options: MarkdownEngineOptions;
    hooks?: MarkdownAnalyzeHooks;
    headings: MarkdownHeading[];
    links: MarkdownLink[];
    fences: MarkdownFence[];
    usedIds: Set<string>;
}

const PUNCTUATION_ESCAPABLE = new Set('!"#$%&\'()*+,-./:;<=>?@[\\]^_`{|}~'.split(''));

const BLOCK_HTML_TAGS = new Set([
    'address',
    'article',
    'aside',
    'base',
    'basefont',
    'blockquote',
    'body',
    'caption',
    'center',
    'col',
    'colgroup',
    'dd',
    'details',
    'dialog',
    'dir',
    'div',
    'dl',
    'dt',
    'fieldset',
    'figcaption',
    'figure',
    'footer',
    'form',
    'frame',
    'frameset',
    'h1',
    'h2',
    'h3',
    'h4',
    'h5',
    'h6',
    'head',
    'header',
    'hr',
    'html',
    'iframe',
    'legend',
    'li',
    'link',
    'main',
    'menu',
    'menuitem',
    'nav',
    'noframes',
    'ol',
    'optgroup',
    'option',
    'p',
    'param',
    'search',
    'section',
    'summary',
    'table',
    'tbody',
    'td',
    'tfoot',
    'th',
    'thead',
    'title',
    'tr',
    'track',
    'ul',
]);

function matchAtxHeading(line: string): { level: number; text: string } | null {
    const match = /^ {0,3}(#{1,6})(?:[ \t]+(.*?))?[ \t]*$/.exec(line);
    if (!match) return null;
    let text = (match[2] || '').trim();
    if (/^#+$/.test(text)) text = '';
    text = text.replace(/[ \t]+#+[ \t]*$/, '').trim();
    return { level: match[1]!.length, text };
}

function isThematicBreak(line: string): boolean {
    return /^ {0,3}((\*[ \t]*){3,}|(-[ \t]*){3,}|(_[ \t]*){3,})$/.test(line);
}

function matchFenceOpen(line: string): { marker: string; info: string; indent: number } | null {
    const match = /^( {0,3})(`{3,}|~{3,})[ \t]*(.*)$/.exec(line);
    if (!match) return null;
    const marker = match[2]!;
    if (marker[0] === '`' && match[3]!.includes('`')) return null;
    return { marker, info: match[3]!.trim(), indent: match[1]!.length };
}

function isFenceClose(line: string, marker: string): boolean {
    const trimmed = line.replace(/^ {0,3}/, '');
    if (trimmed.length < marker.length) return false;
    const char = marker[0]!;
    for (let index = 0; index < trimmed.length; index++) {
        if (trimmed[index] !== char) {
            return /^[ \t]*$/.test(trimmed.slice(index));
        }
    }
    return true;
}

function matchBlockquote(line: string): string | null {
    const match = /^ {0,3}> ?(.*)$/.exec(line);
    return match ? match[1]! : null;
}

interface ListMarker {
    ordered: boolean;
    bullet: string;
    indent: number;
    contentIndent: number;
    content: string;
    start: number;
}

function matchListMarker(line: string): ListMarker | null {
    const match = /^( {0,3})([-+*]|\d{1,9}[.)])([ \t]+)(.*)$/.exec(line);
    if (!match) return null;
    const indent = match[1]!.length;
    const marker = match[2]!;
    const whitespace = match[3]!;
    const ordered = /^\d/.test(marker);
    const contentIndent = indent + marker.length + (whitespace.length > 4 ? 1 : whitespace.length);
    const content = whitespace.length > 4 ? whitespace.slice(1) + match[4]! : match[4]!;
    return {
        ordered,
        bullet: ordered ? marker.slice(-1) : marker,
        indent,
        contentIndent,
        content,
        start: ordered ? Number.parseInt(marker, 10) : 1,
    };
}

function isDelimiterRow(line: string): boolean {
    return /^ {0,3}\|?[ \t]*:?-{1,}:?[ \t]*(\|[ \t]*:?-{1,}:?[ \t]*)*\|?[ \t]*$/.test(line) && line.includes('-');
}

function splitTableRow(line: string): string[] {
    let text = line.trim();
    if (text.startsWith('|')) text = text.slice(1);
    if (text.endsWith('|') && !text.endsWith('\\|')) text = text.slice(0, -1);
    const cells: string[] = [];
    let current = '';
    let inCode = false;
    for (let index = 0; index < text.length; index++) {
        const char = text[index]!;
        if (char === '\\' && index + 1 < text.length) {
            current += char + text[index + 1]!;
            index++;
            continue;
        }
        if (char === '`') inCode = !inCode;
        if (char === '|' && !inCode) {
            cells.push(current.trim());
            current = '';
            continue;
        }
        current += char;
    }
    cells.push(current.trim());
    return cells;
}

function parseTableAlignments(line: string): Array<string | null> {
    return splitTableRow(line).map((cell) => {
        const trimmed = cell.trim();
        const left = trimmed.startsWith(':');
        const right = trimmed.endsWith(':');
        if (left && right) return 'center';
        if (right) return 'right';
        if (left) return 'left';
        return null;
    });
}

function extractEntityAt(source: string, index: number): { text: string; next: number } | null {
    const match = /^&(#\d+|#x[0-9a-fA-F]+|[a-zA-Z][a-zA-Z0-9]{1,31});/.exec(source.slice(index));
    if (!match) return null;
    return { text: match[0], next: index + match[0].length };
}

const AUTOLINK_URI = /^<([a-zA-Z][a-zA-Z0-9+.-]{1,31}:[^\s<>]*)>/;
const AUTOLINK_EMAIL = /^<([a-zA-Z0-9.!#$%&'*+/=?^_`{|}~-]+@[a-zA-Z0-9](?:[a-zA-Z0-9-]{0,61}[a-zA-Z0-9])?(?:\.[a-zA-Z0-9](?:[a-zA-Z0-9-]{0,61}[a-zA-Z0-9])?)*)>/;

function encodeDestination(raw: string): string {
    return raw.replace(/ /g, '%20');
}

function parseLinkDestination(source: string, start: number): { dest: string; end: number } | null {
    let index = start;
    while (index < source.length && /[ \t\n]/.test(source[index]!)) index++;
    if (source[index] === '<') {
        index++;
        let dest = '';
        while (index < source.length && source[index] !== '>' && source[index] !== '\n') {
            if (source[index] === '\\' && index + 1 < source.length) {
                dest += source[index + 1];
                index += 2;
                continue;
            }
            dest += source[index];
            index++;
        }
        if (source[index] !== '>') return null;
        return { dest, end: index + 1 };
    }
    let depth = 0;
    let dest = '';
    while (index < source.length) {
        const char = source[index]!;
        if (/[ \t\n]/.test(char)) break;
        if (char === '(') depth++;
        else if (char === ')') {
            if (depth === 0) break;
            depth--;
        }
        if (char === '\\' && index + 1 < source.length) {
            dest += source[index + 1];
            index += 2;
            continue;
        }
        dest += char;
        index++;
    }
    return { dest, end: index };
}

function parseInlineLinkTarget(
    source: string,
    start: number,
): { href: string; title: string; end: number } | null {
    // start points at '('.
    let index = start + 1;
    while (index < source.length && /[ \t\n]/.test(source[index]!)) index++;
    if (source[index] === ')') return { href: '', title: '', end: index + 1 };
    let href: string;
    if (source[index] === '<') {
        const destination = parseLinkDestination(source, index);
        if (!destination) return null;
        href = destination.dest;
        index = destination.end;
    } else {
        let depth = 0;
        let raw = '';
        while (index < source.length) {
            const char = source[index]!;
            if (/[ \t\n]/.test(char)) break;
            if (char === '(') depth++;
            if (char === ')') {
                if (depth === 0) break;
                depth--;
            }
            if (char === '\\' && index + 1 < source.length) {
                raw += source[index + 1];
                index += 2;
                continue;
            }
            raw += char;
            index++;
        }
        href = raw;
    }
    let title = '';
    while (index < source.length && /[ \t\n]/.test(source[index]!)) index++;
    if (index < source.length && (source[index] === '"' || source[index] === "'" || source[index] === '(')) {
        const quote = source[index] === '(' ? ')' : source[index]!;
        index++;
        let text = '';
        while (index < source.length && source[index] !== quote) {
            if (source[index] === '\\' && index + 1 < source.length) {
                text += source[index + 1];
                index += 2;
                continue;
            }
            text += source[index];
            index++;
        }
        if (source[index] !== quote) return null;
        title = text;
        index++;
        while (index < source.length && /[ \t\n]/.test(source[index]!)) index++;
    }
    if (source[index] !== ')') return null;
    return { href, title, end: index + 1 };
}

function findMatchingBracket(source: string, openIndex: number): number {
    let depth = 0;
    let index = openIndex;
    while (index < source.length) {
        const char = source[index]!;
        if (char === '\\') {
            index += 2;
            continue;
        }
        if (char === '`') {
            let run = 0;
            while (source[index + run] === '`') run++;
            const closing = source.indexOf('`'.repeat(run), index + run);
            index = closing < 0 ? index + run : closing + run;
            continue;
        }
        if (char === '[') depth++;
        else if (char === ']') {
            depth--;
            if (depth === 0) return index;
        }
        index++;
    }
    return -1;
}

function renderInline(source: string, context: DocumentContext, collectLinks: boolean): string {
    let out = '';
    let index = 0;
    const length = source.length;
    const linkify = context.options.linkify;

    const pushLink = (href: string): void => {
        if (collectLinks) context.links.push({ href, text: '' });
    };

    while (index < length) {
        const char = source[index]!;

        if (char === '\\') {
            const next = source[index + 1];
            if (next === '\n') {
                out += '<br>\n';
                index += 2;
                continue;
            }
            if (next && PUNCTUATION_ESCAPABLE.has(next)) {
                out += escapeHtml(next);
                index += 2;
                continue;
            }
            out += '\\';
            index++;
            continue;
        }

        if (char === '`') {
            let run = 0;
            while (source[index + run] === '`') run++;
            const delimiter = '`'.repeat(run);
            const closing = source.indexOf(delimiter, index + run);
            if (closing >= 0) {
                let code = source.slice(index + run, closing).replace(/\n/g, ' ');
                if (code.length >= 2 && code.startsWith(' ') && code.endsWith(' ') && code.trim() !== '') {
                    code = code.slice(1, -1);
                }
                out += `<code>${escapeHtml(code)}</code>`;
                index = closing + run;
                continue;
            }
            out += escapeHtml(delimiter);
            index += run;
            continue;
        }

        if (char === '!' && source[index + 1] === '[') {
            const close = findMatchingBracket(source, index + 1);
            if (close > 0 && source[close + 1] === '(') {
                const target = parseInlineLinkTarget(source, close + 1);
                if (target) {
                    const alt = source.slice(index + 2, close).replace(/[`*_~\[\]]/g, '');
                    const titleAttr = target.title ? ` title="${escapeAttribute(target.title)}"` : '';
                    out += `<img src="${escapeAttribute(encodeDestination(target.href))}" alt="${escapeAttribute(alt)}"${titleAttr}>`;
                    index = target.end;
                    continue;
                }
            }
            out += '!';
            index++;
            continue;
        }

        if (char === '[') {
            const close = findMatchingBracket(source, index);
            if (close > 0 && source[close + 1] === '(') {
                const target = parseInlineLinkTarget(source, close + 1);
                if (target) {
                    let href = target.href;
                    if (context.hooks?.resolveHref) {
                        const rewritten = context.hooks.resolveHref(href);
                        if (typeof rewritten === 'string') href = rewritten;
                    }
                    const inner = renderInline(source.slice(index + 1, close), context, false);
                    const titleAttr = target.title ? ` title="${escapeAttribute(target.title)}"` : '';
                    out += `<a href="${escapeAttribute(encodeDestination(href))}"${titleAttr}>${inner}</a>`;
                    pushLink(href);
                    index = target.end;
                    continue;
                }
            }
            out += '[';
            index++;
            continue;
        }

        if (char === '<') {
            const slice = source.slice(index);
            const uri = AUTOLINK_URI.exec(slice);
            if (uri) {
                const href = uri[1]!;
                out += `<a href="${escapeAttribute(encodeDestination(href))}">${escapeHtml(href)}</a>`;
                pushLink(href);
                index += uri[0].length;
                continue;
            }
            const email = AUTOLINK_EMAIL.exec(slice);
            if (email) {
                const address = email[1]!;
                out += `<a href="mailto:${escapeAttribute(address)}">${escapeHtml(address)}</a>`;
                pushLink(`mailto:${address}`);
                index += email[0].length;
                continue;
            }
            if (context.options.html) {
                const tag = /^<\/?[a-zA-Z][^>]*>|^<!--[\s\S]*?-->/.exec(slice);
                if (tag) {
                    out += tag[0];
                    index += tag[0].length;
                    continue;
                }
            }
            out += '&lt;';
            index++;
            continue;
        }

        if (char === '&') {
            const entity = extractEntityAt(source, index);
            if (entity) {
                out += entity.text;
                index = entity.next;
                continue;
            }
            out += '&amp;';
            index++;
            continue;
        }

        if (char === '*' || char === '_' || char === '~') {
            const doubleDelimiter = char + char;
            if (source.startsWith(doubleDelimiter, index) && source[index + 2] && !/\s/.test(source[index + 2]!)) {
                const closing = findClosingDelimiter(source, index + 2, doubleDelimiter);
                if (closing > index + 2 && !/\s/.test(source[closing - 1]!)) {
                    const tag = char === '~' ? 's' : 'strong';
                    const inner = renderInline(source.slice(index + 2, closing), context, collectLinks);
                    out += `<${tag}>${inner}</${tag}>`;
                    index = closing + 2;
                    continue;
                }
            }
            if (char !== '~') {
                const prev = index > 0 ? source[index - 1]! : '';
                const next = source[index + 1] ?? '';
                const intrawordBlocked = char === '_' && /\w/.test(prev) && /\w/.test(next);
                if (!intrawordBlocked && next && !/\s/.test(next)) {
                    const closing = findClosingDelimiter(source, index + 1, char);
                    if (closing > index + 1 && !/\s/.test(source[closing - 1]!)) {
                        const inner = renderInline(source.slice(index + 1, closing), context, collectLinks);
                        out += `<em>${inner}</em>`;
                        index = closing + 1;
                        continue;
                    }
                }
            }
            out += escapeHtml(char);
            index++;
            continue;
        }

        if (char === '\n') {
            // Two or more trailing spaces before newline → hard break.
            if (/ {2,}$/.test(out)) {
                out = out.replace(/ +$/, '');
                out += '<br>\n';
            } else {
                out += context.options.breaks ? '<br>\n' : '\n';
            }
            index++;
            continue;
        }

        if (linkify && (char === 'h' || char === 'w') && (index === 0 || /[\s(]/.test(source[index - 1]!))) {
            const match = /^(https?:\/\/[^\s<>()]+|www\.[^\s<>()]+)/.exec(source.slice(index));
            if (match) {
                let text = match[1]!;
                let trailing = '';
                while (/[.,;:!?]$/.test(text)) {
                    trailing = text.slice(-1) + trailing;
                    text = text.slice(0, -1);
                }
                if (text.length > 0) {
                    const href = text.startsWith('www.') ? `http://${text}` : text;
                    out += `<a href="${escapeAttribute(href)}">${escapeHtml(text)}</a>`;
                    pushLink(href);
                    if (trailing) out += escapeHtml(trailing);
                    index += match[0].length;
                    continue;
                }
            }
        }

        if (context.options.typographer) {
            if (source.startsWith('---', index)) {
                out += '—';
                index += 3;
                continue;
            }
            if (source.startsWith('--', index)) {
                out += '–';
                index += 2;
                continue;
            }
            if (source.startsWith('...', index)) {
                out += '…';
                index += 3;
                continue;
            }
            const lower = source.slice(index, index + 4).toLowerCase();
            if (lower.startsWith('(c)')) {
                out += '©';
                index += 3;
                continue;
            }
            if (lower.startsWith('(r)')) {
                out += '®';
                index += 3;
                continue;
            }
            if (lower.startsWith('(tm)')) {
                out += '™';
                index += 4;
                continue;
            }
            if (char === '"') {
                const closing = source.indexOf('"', index + 1);
                if (closing > index + 1) {
                    out += '“' + renderInline(source.slice(index + 1, closing), context, collectLinks) + '”';
                    index = closing + 1;
                    continue;
                }
                out += '”';
                index++;
                continue;
            }
            if (char === "'") {
                const prev = index > 0 ? source[index - 1]! : '';
                const next = source[index + 1] ?? '';
                if (/\w/.test(prev) && /\w/.test(next)) {
                    out += '’';
                    index++;
                    continue;
                }
                if (!prev || /\s/.test(prev)) {
                    const closing = source.indexOf("'", index + 1);
                    if (closing > index + 1) {
                        out += '‘' + renderInline(source.slice(index + 1, closing), context, collectLinks) + '’';
                        index = closing + 1;
                        continue;
                    }
                    out += '‘';
                    index++;
                    continue;
                }
                out += '’';
                index++;
                continue;
            }
        }

        out += escapeHtml(char);
        index++;
    }

    return out;
}

function findClosingDelimiter(source: string, start: number, delimiter: string): number {
    let index = start;
    while (index < source.length) {
        if (source[index] === '\\') {
            index += 2;
            continue;
        }
        if (source[index] === '`') {
            let run = 0;
            while (source[index + run] === '`') run++;
            const closing = source.indexOf('`'.repeat(run), index + run);
            index = closing < 0 ? index + run : closing + run;
            continue;
        }
        if (source.startsWith(delimiter, index)) {
            if (delimiter.length === 1 && source[index + 1] === delimiter[0]) {
                index += 2;
                continue;
            }
            return index;
        }
        index++;
    }
    return -1;
}

function renderHeading(
    level: number,
    rawText: string,
    context: DocumentContext,
    prefixAnchor = true,
): string {
    const text = rawText.trim();
    let baseId = slugifyMarkdown(text);
    let id = baseId;
    let suffix = 2;
    while (context.usedIds.has(id)) {
        id = `${baseId}-${suffix}`;
        suffix++;
    }
    context.usedIds.add(id);
    context.headings.push({ level, id, text });
    const inner = renderInline(text, context, false);
    let anchor = '';
    if (prefixAnchor && context.hooks?.headingAnchor) {
        const href = context.hooks.headingAnchor({ id, text, level });
        if (typeof href === 'string' && href) {
            anchor = `<a href="${escapeAttribute(href)}" class="h-anchor" aria-hidden="true" tabindex="-1">#</a>`;
        }
    }
    return `<h${level} id="${escapeAttribute(id)}">${inner}${anchor}</h${level}>`;
}

function renderFence(info: string, content: string, context: DocumentContext, lineStart: number, lineEnd: number): string {
    const trimmedInfo = info.trim();
    const lang = (trimmedInfo.split(/\s+/)[0] || '').toLowerCase();
    context.fences.push({ lang, info: trimmedInfo, content, lineStart, lineEnd });
    let body = escapeHtml(content);
    if (context.hooks?.highlight) {
        const highlighted = context.hooks.highlight(content, lang);
        if (typeof highlighted === 'string' && highlighted.length > 0) {
            if (/^\s*<pre/i.test(highlighted)) return highlighted;
            body = highlighted;
        }
    }
    const classAttr = lang ? ` class="language-${escapeAttribute(lang)}"` : '';
    return `<pre><code${classAttr}>${body}</code></pre>`;
}

function startsBlock(line: string, options: MarkdownEngineOptions): boolean {
    if (/^\s*$/.test(line)) return true;
    if (matchAtxHeading(line)) return true;
    if (isThematicBreak(line)) return true;
    if (matchFenceOpen(line)) return true;
    if (matchBlockquote(line) !== null) return true;
    if (matchListMarker(line)) return true;
    if (options.html && isHtmlBlockStart(line)) return true;
    return false;
}

function isHtmlBlockStart(line: string): boolean {
    if (/^ {0,3}<!--/.test(line)) return true;
    const match = /^ {0,3}<\/?([a-zA-Z][a-zA-Z0-9-]*)(\s|>|\/?>|$)/.exec(line);
    if (!match) return false;
    return BLOCK_HTML_TAGS.has(match[1]!.toLowerCase());
}

interface BlockRenderOptions {
    tight: boolean;
    nested: boolean;
}

function renderBlocks(lines: string[], context: DocumentContext, blockOptions: BlockRenderOptions): string {
    const options = context.options;
    const blocks: string[] = [];
    let index = 0;
    let baseOffset = 0;

    while (index < lines.length) {
        const line = lines[index]!;
        if (/^\s*$/.test(line)) {
            index++;
            continue;
        }

        // Fenced code
        const fence = matchFenceOpen(line);
        if (fence) {
            const indent = fence.indent;
            index++;
            const bodyLines: string[] = [];
            const startLine = baseOffset + index;
            while (index < lines.length && !isFenceClose(lines[index]!, fence.marker)) {
                bodyLines.push(lines[index]!.replace(new RegExp(`^ {0,${indent}}`), ''));
                index++;
            }
            if (index < lines.length) index++;
            const endLine = baseOffset + index;
            const content = bodyLines.length > 0 ? `${bodyLines.join('\n')}\n` : '';
            blocks.push(renderFence(fence.info, content, context, startLine, endLine));
            continue;
        }

        // ATX heading
        const heading = matchAtxHeading(line);
        if (heading) {
            blocks.push(renderHeading(heading.level, heading.text, context));
            index++;
            continue;
        }

        // Thematic break
        if (isThematicBreak(line)) {
            blocks.push('<hr>');
            index++;
            continue;
        }

        // Blockquote
        if (matchBlockquote(line) !== null) {
            const quoteLines: string[] = [];
            while (index < lines.length) {
                const current = lines[index]!;
                const stripped = matchBlockquote(current);
                if (stripped !== null) {
                    quoteLines.push(stripped);
                    index++;
                    continue;
                }
                if (/^\s*$/.test(current)) break;
                // Lazy continuation paragraph text joins the quote.
                if (!startsBlock(current, options) && quoteLines.length > 0 && !/^\s*$/.test(quoteLines[quoteLines.length - 1]!)) {
                    quoteLines.push(current);
                    index++;
                    continue;
                }
                break;
            }
            const inner = renderBlocks(quoteLines, context, { tight: false, nested: true });
            blocks.push(`<blockquote>\n${inner}\n</blockquote>`);
            continue;
        }

        // List
        const listMarker = matchListMarker(line);
        if (listMarker) {
            const listResult = renderList(lines, index, listMarker, context);
            blocks.push(listResult.html);
            index = listResult.next;
            continue;
        }

        // GFM table
        if (line.includes('|') && index + 1 < lines.length && isDelimiterRow(lines[index + 1]!)) {
            const headerCells = splitTableRow(line);
            const alignments = parseTableAlignments(lines[index + 1]!);
            index += 2;
            const rows: string[][] = [];
            while (index < lines.length && !/^\s*$/.test(lines[index]!) && lines[index]!.includes('|')) {
                rows.push(splitTableRow(lines[index]!));
                index++;
            }
            const alignAttr = (column: number): string => {
                const alignment = alignments[column];
                return alignment ? ` style="text-align:${alignment}"` : '';
            };
            let html = '<table>\n<thead>\n<tr>\n';
            for (let column = 0; column < headerCells.length; column++) {
                html += `<th${alignAttr(column)}>${renderInline(headerCells[column] || '', context, true)}</th>\n`;
            }
            html += '</tr>\n</thead>\n';
            if (rows.length > 0) {
                html += '<tbody>\n';
                for (const row of rows) {
                    html += '<tr>\n';
                    for (let column = 0; column < headerCells.length; column++) {
                        html += `<td${alignAttr(column)}>${renderInline(row[column] || '', context, true)}</td>\n`;
                    }
                    html += '</tr>\n';
                }
                html += '</tbody>\n';
            }
            html += '</table>';
            blocks.push(html);
            continue;
        }

        // Raw HTML block
        if (options.html && isHtmlBlockStart(line)) {
            const htmlLines: string[] = [line];
            index++;
            if (/^ {0,3}<!--/.test(line) && !line.includes('-->')) {
                while (index < lines.length) {
                    htmlLines.push(lines[index]!);
                    if (lines[index]!.includes('-->')) {
                        index++;
                        break;
                    }
                    index++;
                }
            } else {
                while (index < lines.length && !/^\s*$/.test(lines[index]!)) {
                    htmlLines.push(lines[index]!);
                    index++;
                }
            }
            blocks.push(htmlLines.join('\n'));
            continue;
        }

        // Indented code block (top-level only)
        if (!blockOptions.nested && /^( {4}|\t)/.test(line)) {
            const codeLines: string[] = [];
            while (index < lines.length) {
                const current = lines[index]!;
                if (/^( {4}|\t)/.test(current)) {
                    codeLines.push(current.replace(/^( {4}|\t)/, ''));
                    index++;
                } else if (/^\s*$/.test(current)) {
                    codeLines.push('');
                    index++;
                } else {
                    break;
                }
            }
            while (codeLines.length > 0 && codeLines[codeLines.length - 1] === '') codeLines.pop();
            blocks.push(`<pre><code>${escapeHtml(`${codeLines.join('\n')}\n`)}</code></pre>`);
            continue;
        }

        // Paragraph (may be a setext heading)
        const paragraphLines: string[] = [line];
        index++;
        let setextLevel = 0;
        while (index < lines.length) {
            const current = lines[index]!;
            if (/^\s*$/.test(current)) break;
            const setext = /^ {0,3}(=+|-+)[ \t]*$/.exec(current);
            if (setext) {
                setextLevel = setext[1]![0] === '=' ? 1 : 2;
                index++;
                break;
            }
            if (startsBlock(current, options)) break;
            if (isDelimiterRow(current) && paragraphLines.length === 1 && paragraphLines[0]!.includes('|')) break;
            paragraphLines.push(current);
            index++;
        }
        const raw = paragraphLines.map((part) => part.replace(/^ {0,3}/, '')).join('\n').trimEnd();
        if (setextLevel > 0) {
            blocks.push(renderHeading(setextLevel, raw.replace(/\n/g, ' '), context));
        } else {
            const inline = renderInline(raw, context, true);
            blocks.push(blockOptions.tight ? inline : `<p>${inline}</p>`);
        }
    }

    return blocks.join('\n');
}

function renderList(
    lines: string[],
    start: number,
    first: ListMarker,
    context: DocumentContext,
): { html: string; next: number } {
    const items: string[][] = [];
    let index = start;
    let loose = false;
    const ordered = first.ordered;
    const baseIndent = first.indent;

    while (index < lines.length) {
        const marker = matchListMarker(lines[index]!);
        if (!marker || marker.ordered !== ordered || marker.indent !== baseIndent || marker.bullet !== first.bullet) {
            break;
        }
        const itemLines: string[] = [marker.content];
        index++;
        let pendingBlank = false;
        let hadBlankInside = false;
        while (index < lines.length) {
            const current = lines[index]!;
            if (/^\s*$/.test(current)) {
                pendingBlank = true;
                index++;
                continue;
            }
            const leading = (current.match(/^ */) || [''])[0]!.length;
            const nextMarker = matchListMarker(current);
            if (nextMarker && nextMarker.indent <= baseIndent) break;
            if (leading >= marker.contentIndent) {
                if (pendingBlank) {
                    hadBlankInside = true;
                    itemLines.push('');
                    pendingBlank = false;
                }
                itemLines.push(current.slice(marker.contentIndent));
                index++;
                continue;
            }
            if (nextMarker && nextMarker.indent > baseIndent) {
                if (pendingBlank) {
                    hadBlankInside = true;
                    itemLines.push('');
                    pendingBlank = false;
                }
                // Nested list with shallower indentation than the content column.
                itemLines.push(current.slice(Math.min(leading, baseIndent + 2)));
                index++;
                continue;
            }
            if (!pendingBlank && !startsBlock(current, context.options)) {
                itemLines.push(current.trimStart());
                index++;
                continue;
            }
            break;
        }
        if (pendingBlank && index < lines.length) {
            const nextMarker = matchListMarker(lines[index]!);
            if (nextMarker && nextMarker.ordered === ordered && nextMarker.indent === baseIndent) {
                loose = true;
            }
        }
        if (hadBlankInside) loose = true;
        while (itemLines.length > 0 && /^\s*$/.test(itemLines[itemLines.length - 1]!)) itemLines.pop();
        items.push(itemLines);
    }

    const tag = ordered ? 'ol' : 'ul';
    const startAttr = ordered && first.start !== 1 ? ` start="${first.start}"` : '';
    const body = items
        .map((itemLines) => `<li>${renderBlocks(itemLines, context, { tight: !loose, nested: true })}</li>`)
        .join('\n');
    return { html: `<${tag}${startAttr}>\n${body}\n</${tag}>`, next: index };
}

/** Render and analyze Markdown source with explicit engine options and hooks. */
export function analyzeMarkdownSource(
    source: string,
    options: MarkdownEngineOptions,
    hooks?: MarkdownAnalyzeHooks,
): MarkdownAnalysis {
    const normalized = String(source ?? '').replace(/\r\n?/g, '\n');
    const lines = normalized.split('\n');
    if (lines.length > 0 && lines[lines.length - 1] === '') lines.pop();
    const context: DocumentContext = {
        options,
        hooks,
        headings: [],
        links: [],
        fences: [],
        usedIds: new Set(),
    };
    const html = renderBlocks(lines, context, { tight: false, nested: false });
    return {
        html,
        headings: context.headings,
        links: context.links,
        fences: context.fences,
    };
}
