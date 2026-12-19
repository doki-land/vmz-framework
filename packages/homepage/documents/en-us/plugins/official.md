# Official plugin whitelist

| Package                  | Author surface                          | Notes              |
|--------------------------|-----------------------------------------|--------------------|
| `@vmz/plugin`            | `definePlugin` / `defineConfig`         | Protocol           |
| `@vmz/plugin-markdown-it` | `<Markdown>` / `engines.markdown`      | `engines.markdown` |
| `@vmz/plugin-katex`      | `<Katex>` / `<Math engine="katex">`     | `engines.math`     |
| `@vmz/plugin-mathjax`    | `<Mathjax>` / `<Math engine="mathjax">` | `engines.math`     |
| `@vmz/plugin-shiki`      | `<Shiki>` / `<Code engine="shiki">`     | `engines.code`     |
| `@vmz/plugin-monaco`     | `<Monaco>`                              | Concrete component |
| `@vmz/plugin-codemirror` | `<Codemirror>`                          | Concrete component |
| `@vmz/plugin-mermaid`    | `<Mermaid>`                             | Concrete component |
| `@vmz/plugin-echarts`    | `<Echarts>`                             | Concrete component |
| `@vmz/plugin-iconify`    | `<Iconify>`                             | Concrete component |

**Engine slots are only math / code.** Those contracts are homogeneous enough for `<Math>` / `<Code>` facades. Monaco,
Mermaid, ECharts, and Iconify differ too much in capability — use the concrete tags; no
`<Editor>` / `<Diagram>` / `<Chart>` / `<Icon>` facades.

**External engines are explicit peer dependencies.** Plugin packages do not bundle third-party implementations;
interop adapters require the application to install the matching peer: `katex`, `@mathjax/src`, `shiki`
(with `@shikijs/langs` / `@shikijs/themes`), `monaco-editor`, `codemirror` (with `@codemirror/view` /
`@codemirror/state`), `mermaid`, `echarts`, and `@iconify/utils`. Markdown is rendered by the in-tree engine in
`@vmz/plugin-markdown-it`; no extra parser dependency is needed.

**vs DaVinci:** ECharts / Mermaid are VMZ media components. DaVinci is parallel and not production-ready; prefer
`<Echarts>` for shipping charts.

```ts
import {defineConfig} from 'vmz';
import markdownIt from '@vmz/plugin-markdown-it';
import katex from '@vmz/plugin-katex';
import shiki from '@vmz/plugin-shiki';
import monaco from '@vmz/plugin-monaco';
import mermaid from '@vmz/plugin-mermaid';
import echarts from '@vmz/plugin-echarts';
import iconify from '@vmz/plugin-iconify';

export default defineConfig({
    plugins: [markdownIt(), katex(), shiki(), monaco(), mermaid(), echarts(), iconify()],
    engines: {
        markdown: 'markdown-it',
        math: 'katex',
        code: 'shiki',
    },
});
```

See [Relative to the default path](./not-recommended.md).
