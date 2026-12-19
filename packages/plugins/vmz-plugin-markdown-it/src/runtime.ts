/**
 * Deterministic CommonMark-ish subset for documents + `<Markdown>` .
 *
 * Backed by the in-tree Markdown engine (no third-party `markdown-it` package).
 */
import {
    analyzeMarkdownSource,
    slugifyMarkdown,
    type MarkdownEngineOptions,
} from './engine.js';

export type MarkdownItRuntimeOptions = {
    /** Allow raw HTML in Markdown (default `false`). */
    html?: boolean;
    /** Autoconvert URL-like text to links (default `true`). */
    linkify?: boolean;
    /** Typographic replacements (default `false`). */
    typographer?: boolean;
    /** Convert single newlines to `<br>` (default `false`). */
    breaks?: boolean;
};

export type MarkdownAnalyzeHooks = {
    /**
     * Build-time fence highlighter (sync). Return value is injected as the
     * fence's inner HTML; return '' to fall back to escaped code.
     */
    highlight?: (code: string, lang: string) => string;
    /**
     * Rewrite an author link href (e.g. `.md` relatives → site routes).
     * Return `null`/`undefined` to keep the original href.
     */
    resolveHref?: (href: string) => string | null | undefined;
    /**
     * Build-time heading anchor. Return the anchor href (usually `#<id>`) to
     * append a self-link inside the heading; `null`/`undefined` skips it.
     * The anchor is real markup — usable without JavaScript.
     */
    headingAnchor?: (heading: { id: string; text: string; level: number }) => string | null | undefined;
};

const DEFAULT_OPTIONS: Required<MarkdownItRuntimeOptions> = {
    html: false,
    linkify: true,
    typographer: false,
    breaks: false,
};

let options: Required<MarkdownItRuntimeOptions> = { ...DEFAULT_OPTIONS };

/**
 * Configure the renderer before use (also called by the `markdownIt()` plugin factory).
 */
export function configureMarkdownIt(next: MarkdownItRuntimeOptions = {}): void {
    options = {
        html: next.html ?? DEFAULT_OPTIONS.html,
        linkify: next.linkify ?? DEFAULT_OPTIONS.linkify,
        typographer: next.typographer ?? DEFAULT_OPTIONS.typographer,
        breaks: next.breaks ?? DEFAULT_OPTIONS.breaks,
    };
}

/** Current renderer options (tests / diagnostics). */
export function getMarkdownItOptions(): Required<MarkdownItRuntimeOptions> {
    return { ...options };
}

/**
 * @param {string} source
 * @returns {string} HTML fragment (no wrapping document)
 */
export function renderMarkdown(source) {
    return analyzeMarkdownSource(String(source ?? ''), options as MarkdownEngineOptions).html;
}

/**
 * @param {string} source
 * @returns {{
 * html: string,
 * headings: Array<{ level: number, id: string, text: string }>,
 * links: Array<{ href: string, text: string }>,
 * fences: Array<{ lang: string, info: string, content: string, lineStart: number, lineEnd: number }>
 * }}
 */
export function analyzeMarkdown(source, hooks?: MarkdownAnalyzeHooks) {
    return analyzeMarkdownSource(String(source ?? ''), options as MarkdownEngineOptions, hooks);
}

/** @param {string} text */
export function slugify(text) {
    return slugifyMarkdown(text);
}
