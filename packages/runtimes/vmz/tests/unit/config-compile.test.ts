/**
 * Config precompilation contract: vmz.config.ts and local TS plugins become
 * plain ESM in the project cache, with mirrored relative layout, stable
 * content keys and explicit failures for unresolvable graphs.
 */
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import test from 'node:test';
import { fileURLToPath, pathToFileURL } from 'node:url';
import {
    configCacheRoot,
    planConfigGraph,
    prepareHostModuleHref,
    type ConfigCompilerNative,
} from '../../src/workspace/config-compile.ts';

const here = path.dirname(fileURLToPath(import.meta.url));

/** Stand-in for the native entry points; behaviour matches the binding contract. */
const stubNative: ConfigCompilerNative = {
    transpileTypeScript(source) {
        const code = source
            .replace(/^import\s+type\s[^\n]*\n/gm, '')
            .replace(/:\s*(number|string|boolean|any|void|Foo)\b/g, '');
        return { code };
    },
    collectModuleSpecifiers(source) {
        const out: string[] = [];
        for (const match of source.matchAll(/(?:from|import)\s*\(?['"]([^'"]+)['"]\)?/g)) out.push(match[1]);
        return out;
    },
    rewriteModuleSpecifiers(source, rulesJson) {
        const rules = JSON.parse(rulesJson ?? '{}') as { exact?: Record<string, string> };
        const exact = rules.exact ?? {};
        let out = source;
        for (const [from, to] of Object.entries(exact)) {
            out = out.split(`'${from}'`).join(`'${to}'`).split(`"${from}"`).join(`"${to}"`);
        }
        return out;
    },
    rewriteImportMeta(source, url, dirname, filename) {
        let out = source.split('import.meta.url').join(JSON.stringify(url));
        if (dirname) out = out.split('import.meta.dirname').join(JSON.stringify(dirname));
        if (filename) out = out.split('import.meta.filename').join(JSON.stringify(filename));
        return out;
    },
};

function fixture(files: Record<string, string>): string {
    const root = fs.mkdtempSync(path.join(here, '.tmp-config-compile-'));
    for (const [rel, content] of Object.entries(files)) {
        const full = path.join(root, rel);
        fs.mkdirSync(path.dirname(full), { recursive: true });
        fs.writeFileSync(full, content);
    }
    return root;
}

test('compiles a TS config graph into mirrored ESM and imports cleanly', async () => {
    const project = fixture({
        'package.json': JSON.stringify({ name: 'cfg-fixture', type: 'module' }),
        'plugins/helper.ts': 'export const helper = (x: number): number => x + 1;\nexport function label(): string { return "cfg"; }\n',
        'config-data.json': '{"id":"adjacent"}\n',
        'vmz.config.ts': [
            "import type { Foo } from './types.js';",
            "import { readFileSync } from 'node:fs';",
            "import path from 'node:path';",
            "import { helper, label } from './plugins/helper.ts';",
            "const data = JSON.parse(readFileSync(new URL('./config-data.json', import.meta.url), 'utf8'));",
            "const viaDir = JSON.parse(readFileSync(path.join(import.meta.dirname, 'config-data.json'), 'utf8'));",
            'export default { value: helper(41), name: label(), adjacent: data.id, dirname: viaDir.id };',
            '',
        ].join('\n'),
    });
    try {
        const entry = path.join(project, 'vmz.config.ts');
        const href = prepareHostModuleHref(project, entry, stubNative);
        assert.ok(href.endsWith('/vmz.config.mjs'), href);
        assert.ok(href.includes('/node_modules/.cache/vmz-config/'), href);
        const mod = await import(href);
        assert.deepEqual(mod.default, { value: 42, name: 'cfg', adjacent: 'adjacent', dirname: 'adjacent' });

        // Stable content key → same compiled directory on repeat.
        assert.equal(prepareHostModuleHref(project, entry, stubNative), href);

        const plan = planConfigGraph(project, entry, stubNative);
        const compiled = plan.find((item) => item.rel === 'vmz.config.ts');
        assert.equal(compiled?.rewrites['./plugins/helper.ts'], './plugins/helper.mjs');
        assert.ok(plan.some((item) => item.outRel === 'plugins/helper.mjs'));
    } finally {
        fs.rmSync(project, { recursive: true, force: true });
    }
});

test('missing relative imports fail with file and specifier', () => {
    const project = fixture({
        'package.json': JSON.stringify({ name: 'cfg-fixture', type: 'module' }),
        'vmz.config.ts': "import './nope.ts';\nexport default {};\n",
    });
    try {
        assert.throws(
            () => prepareHostModuleHref(project, path.join(project, 'vmz.config.ts'), stubNative),
            /cannot resolve '\.\/nope\.ts' imported from vmz\.config\.ts/,
        );
    } finally {
        fs.rmSync(project, { recursive: true, force: true });
    }
});

test('modules resolving outside the project root are rejected', () => {
    const root = fs.mkdtempSync(path.join(here, '.tmp-config-compile-'));
    try {
        const project = path.join(root, 'app');
        fs.mkdirSync(project, { recursive: true });
        fs.writeFileSync(path.join(project, 'package.json'), JSON.stringify({ name: 'app', type: 'module' }));
        fs.writeFileSync(path.join(root, 'outside.ts'), 'export const x = 1;\n');
        fs.writeFileSync(path.join(project, 'vmz.config.ts'), "import '../outside.ts';\nexport default {};\n");
        assert.throws(
            () => prepareHostModuleHref(project, path.join(project, 'vmz.config.ts'), stubNative),
            /outside the project root/,
        );
    } finally {
        fs.rmSync(root, { recursive: true, force: true });
    }
});

test('plain JS entries are imported as-is without touching the cache', () => {
    const project = fixture({
        'package.json': JSON.stringify({ name: 'cfg-fixture', type: 'module' }),
        'vmz.config.mjs': 'export default { ok: true };\n',
    });
    try {
        const entry = path.join(project, 'vmz.config.mjs');
        assert.equal(prepareHostModuleHref(project, entry, stubNative), pathToFileURL(entry).href);
        assert.equal(fs.existsSync(configCacheRoot(project)), false);
    } finally {
        fs.rmSync(project, { recursive: true, force: true });
    }
});
