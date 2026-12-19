# 官方插件白名单

媒体 / 文档 / 编辑类有引擎阻抗，由官方维护。

| 包                       | 作者表面                                | 说明           |
|--------------------------|-----------------------------------------|----------------|
| `@vmz/plugin`            | `definePlugin` / `defineConfig`         | 协议           |
| `@vmz/plugin-markdown-it` | `<Markdown>` / `engines.markdown`     | `engines.markdown` |
| `@vmz/plugin-katex`      | `<Katex>` / `<Math engine="katex">`     | `engines.math` |
| `@vmz/plugin-mathjax`    | `<Mathjax>` / `<Math engine="mathjax">` | `engines.math` |
| `@vmz/plugin-shiki`      | `<Shiki>` / `<Code engine="shiki">`     | `engines.code` |
| `@vmz/plugin-monaco`     | `<Monaco>`                              | 具体组件       |
| `@vmz/plugin-codemirror` | `<Codemirror>`                          | 具体组件       |
| `@vmz/plugin-mermaid`    | `<Mermaid>`                             | 具体组件       |
| `@vmz/plugin-echarts`    | `<Echarts>`                             | 具体组件       |
| `@vmz/plugin-iconify`    | `<Iconify>`                             | 具体组件       |

**引擎槽仅 math / code：** 只有公式与代码高亮合同够同质，才 materialize `<Math>` / `<Code>`。Monaco、Mermaid、ECharts、Iconify
能力参差大，直接用组件名，不做 `<Editor>` / `<Diagram>` / `<Chart>` / `<Icon>` facade。

**外部引擎走显式 peer 依赖：** 插件包本身不打包第三方实现；需要外部产品的互操作扩展由应用自行安装对应
peer：`katex`、`@mathjax/src`、`shiki`（含 `@shikijs/langs` / `@shikijs/themes`）、`monaco-editor`、
`codemirror`（含 `@codemirror/view` / `@codemirror/state`）、`mermaid`、`echarts`、`@iconify/utils`。
Markdown 由 `@vmz/plugin-markdown-it` 的内建引擎渲染，不需要额外 parser 依赖。

**与 DaVinci：** ECharts / Mermaid 是 VMZ 媒体组件；DaVinci 平行且未稳，产品图表优先 `<Echarts>`。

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

下一步：读 [与默认路径的关系](./not-recommended.md)。
