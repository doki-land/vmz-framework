/**
 * In-tree Markdown engine behind `@vmz/plugin-markdown-it/runtime`.
 */
import { describe, it } from 'node:test';
import { expect } from '../../../../../scripts/test/expect.mjs';
import {
    analyzeMarkdown,
    configureMarkdownIt,
    renderMarkdown,
    slugify,
} from '@vmz/plugin-markdown-it/runtime';

describe('markdown engine', () => {
    it('renders headings with stable ids, dedupe and heading anchor hooks', () => {
        configureMarkdownIt();
        const result = analyzeMarkdown('# Hello\n\n## Requirements\n\n## Requirements\n', {
            headingAnchor: (heading) => (heading.level >= 2 ? `#${heading.id}` : null),
        });
        expect(result.headings.map((h) => h.id)).toEqual(['hello', 'requirements', 'requirements-2']);
        expect(result.html).toBe(
            '<h1 id="hello">Hello</h1>\n<h2 id="requirements">Requirements<a href="#requirements" class="h-anchor" aria-hidden="true" tabindex="-1">#</a></h2>\n<h2 id="requirements-2">Requirements<a href="#requirements-2" class="h-anchor" aria-hidden="true" tabindex="-1">#</a></h2>',
        );
    });

    it('renders inline code, emphasis, strike, links, images, autolinks and bare URLs', () => {
        configureMarkdownIt();
        const html = renderMarkdown(
            'Use `vmz build` with **bold**, *em*, ~~gone~~, [guide](./guide.md "Guide"), ![logo](./logo.png), <https://vmz.dev>, and https://example.com/path.',
        );
        expect(html).toBe(
            '<p>Use <code>vmz build</code> with <strong>bold</strong>, <em>em</em>, <s>gone</s>, <a href="./guide.md" title="Guide">guide</a>, <img src="./logo.png" alt="logo">, <a href="https://vmz.dev">https://vmz.dev</a>, and <a href="https://example.com/path">https://example.com/path</a>.</p>',
        );
    });

    it('rewrites link hrefs and collects links in document order', () => {
        configureMarkdownIt();
        const result = analyzeMarkdown('[a](./a.md) and [b](/guide/x.md)\n\n- [nested](./nested.md)\n', {
            resolveHref: (href) => (href.endsWith('.md') ? href.replace(/\.md$/, '') : href),
        });
        expect(result.links.map((link) => link.href)).toEqual(['./a', '/guide/x', './nested']);
        expect(result.html.includes('href="./a"')).toBe(true);
        expect(result.html.includes('href="./nested"')).toBe(true);
    });

    it('renders fences with info metadata, line numbers and highlight hooks', () => {
        configureMarkdownIt();
        const result = analyzeMarkdown('# Title\n\n```ts\nconst x = 1;\n```\n\n~~~bash\necho hi\n~~~\n', {
            highlight: (code, lang) => (lang === 'ts' ? `<span style="color:#00f">${code.trimEnd()}</span>` : ''),
        });
        expect(result.fences.length).toBe(2);
        expect(result.fences[0]).toEqual({
            lang: 'ts',
            info: 'ts',
            content: 'const x = 1;\n',
            lineStart: 3,
            lineEnd: 5,
        });
        expect(result.fences[1].lang).toBe('bash');
        expect(result.html.includes('<pre><code class="language-ts"><span style="color:#00f">const x = 1;</span></code></pre>')).toBe(true);
        expect(result.html.includes('<pre><code class="language-bash">echo hi\n</code></pre>')).toBe(true);
    });

    it('renders nested unordered and ordered lists', () => {
        configureMarkdownIt();
        const html = renderMarkdown(
            '- [One](./one.md)\n- [Two](./two.md)\n  - [Nested](./nested.md)\n\n1. First\n2. Second\n',
        );
        expect(html.includes('<ul>\n<li><a href="./one.md">One</a></li>')).toBe(true);
        expect(html.includes('<ul>\n<li><a href="./nested.md">Nested</a></li>\n</ul></li>')).toBe(true);
        expect(html.includes('<ol>\n<li>First</li>\n<li>Second</li>\n</ol>')).toBe(true);
    });

    it('renders blockquotes, tables, thematic breaks and setext headings', () => {
        configureMarkdownIt();
        const html = renderMarkdown(
            '> quoted **text**\n\n| Name | Align |\n| --- | :---: |\n| a | b |\n\n---\n\nSetext\n======\n',
        );
        expect(html.includes('<blockquote>\n<p>quoted <strong>text</strong></p>\n</blockquote>')).toBe(true);
        expect(html.includes('<table>')).toBe(true);
        expect(html.includes('<th>Name</th>')).toBe(true);
        expect(html.includes('<td style="text-align:center">b</td>')).toBe(true);
        expect(html.includes('<hr>')).toBe(true);
        expect(html.includes('<h1 id="setext">Setext</h1>')).toBe(true);
    });

    it('escapes raw HTML by default, honors options and slugify', () => {
        configureMarkdownIt({ html: false, linkify: false, breaks: false });
        expect(renderMarkdown('<span>x</span>\n<a>\n')).toBe('<p>&lt;span&gt;x&lt;/span&gt;\n&lt;a&gt;</p>');
        configureMarkdownIt({ html: true });
        expect(renderMarkdown('<div class="x">raw</div>\n')).toBe('<div class="x">raw</div>');
        configureMarkdownIt({ breaks: true, linkify: false });
        expect(renderMarkdown('a\nb')).toBe('<p>a<br>\nb</p>');
        configureMarkdownIt();
        expect(slugify('Vue 熟悉型表面：快速?')).toBe('vue-熟悉型表面快速');
    });

    it('applies typographic replacements when enabled', () => {
        configureMarkdownIt({ typographer: true });
        const html = renderMarkdown('"quoted" -- dash --- ... \'single\' don\'t (c) (r) (tm)');
        expect(html).toBe('<p>“quoted” – dash — … ‘single’ don’t © ® ™</p>');
        configureMarkdownIt();
        expect(renderMarkdown('"quoted" -- dash')).toBe('<p>&quot;quoted&quot; -- dash</p>');
    });
});
