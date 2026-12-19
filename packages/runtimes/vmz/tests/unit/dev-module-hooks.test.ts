/**
 * Dev-server module hook policies: shared between the synchronous
 * `module.registerHooks` engine (new Node) and the async `module.register`
 * loader worker used on older supported Node releases.
 */
import assert from 'node:assert/strict';
import { register } from 'node:module';
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import path from 'node:path';
import test from 'node:test';
import { fileURLToPath, pathToFileURL } from 'node:url';
import {
    createAppResolveState,
    createDevTokenState,
    decorateDevTokenResult,
    jsonModuleLoad,
    loadSync,
    resolveSync,
} from '../../../vmz-runtime/src/host/serve/hook-policies.ts';

const here = path.dirname(fileURLToPath(import.meta.url));

function fixture(): { root: string; project: string; dist: string } {
    const root = mkdtempSync(path.join(here, '.tmp-dev-hooks-'));
    const project = path.join(root, 'project');
    const dist = path.join(project, 'dist');
    mkdirSync(path.join(project, 'node_modules', 'demo-pkg'), { recursive: true });
    mkdirSync(dist, { recursive: true });
    writeFileSync(path.join(project, 'package.json'), JSON.stringify({ name: 'proj', type: 'module' }));
    writeFileSync(
        path.join(project, 'node_modules', 'demo-pkg', 'package.json'),
        JSON.stringify({ name: 'demo-pkg', type: 'module', main: 'index.js' }),
    );
    writeFileSync(path.join(project, 'node_modules', 'demo-pkg', 'index.js'), 'export const answer = 42;\n');
    writeFileSync(path.join(dist, 'data.json'), '{"hello":"world"}\n');
    writeFileSync(path.join(dist, 'dep.mjs'), 'export const depUrl = import.meta.url;\n');
    writeFileSync(
        path.join(dist, 'app.mjs'),
        ["import { answer } from 'demo-pkg';", "import data from './data.json';", 'export const result = { answer, hello: data.hello };', ''].join('\n'),
    );
    writeFileSync(path.join(dist, 'token-entry.mjs'), "export { depUrl } from './dep.mjs';\n");
    return { root, project, dist };
}

test('app-resolve redirects bare imports from dist modules to the project root', () => {
    const { root, project, dist } = fixture();
    try {
        const state = createAppResolveState(project, dist);
        const parent = pathToFileURL(path.join(dist, 'app.mjs')).href;
        const calls: Array<{ specifier: string; parentURL: string }> = [];
        resolveSync(state, 'demo-pkg', { parentURL: parent }, (specifier, context) => {
            calls.push({ specifier, parentURL: context.parentURL });
            return { url: 'file:///resolved.js' };
        });
        assert.equal(calls.length, 1);
        assert.equal(calls[0].parentURL, pathToFileURL(path.join(project, 'package.json')).href);

        // Outside the dist tree the hook leaves resolution untouched.
        const outsideCalls: string[] = [];
        resolveSync(
            state,
            'demo-pkg',
            { parentURL: pathToFileURL(path.join(project, 'src', 'x.mjs')).href },
            (specifier) => {
                outsideCalls.push(specifier);
                return { url: 'file:///outside.js' };
            },
        );
        assert.deepEqual(outsideCalls, ['demo-pkg']);

        // Relative specifiers are never redirected.
        const relCalls: string[] = [];
        resolveSync(state, './local.mjs', { parentURL: parent }, (_specifier, context) => {
            relCalls.push(context.parentURL);
            return { url: 'file:///local' };
        });
        assert.deepEqual(relCalls, [parent]);
    } finally {
        rmSync(root, { recursive: true, force: true });
    }
});

test('app-resolve JSON load returns an ESM default export and passes others through', () => {
    const { root, project, dist } = fixture();
    try {
        const state = createAppResolveState(project, dist);
        const loaded = loadSync(state, pathToFileURL(path.join(dist, 'data.json')).href, {}, () => {
            throw new Error('should not fall through for json');
        });
        assert.equal(loaded?.format, 'module');
        assert.match(String(loaded?.source), /export default \{"hello":"world"\}/);

        let passthrough = 0;
        loadSync(state, pathToFileURL(path.join(dist, 'app.mjs')).href, {}, () => {
            passthrough += 1;
            return { format: 'module' };
        });
        assert.equal(passthrough, 1);
        assert.equal(jsonModuleLoad('file:///missing.json'), null);
    } finally {
        rmSync(root, { recursive: true, force: true });
    }
});

test('dev-token propagates the parent generation to relative dist imports', () => {
    const { root, dist } = fixture();
    try {
        const state = createDevTokenState(dist);
        const parent = `${pathToFileURL(path.join(dist, 'token-entry.mjs')).href}?t=gen7`;
        const depUrl = pathToFileURL(path.join(dist, 'dep.mjs')).href;
        const decorated = decorateDevTokenResult(state, './dep.mjs', parent, { url: depUrl, format: 'module' });
        assert.equal(decorated.url, `${depUrl}?t=gen7`);
        assert.equal(decorated.shortCircuit, true);

        // Already tagged with the same generation → untouched.
        const already = decorateDevTokenResult(state, './dep.mjs', parent, { url: `${depUrl}?t=gen7` });
        assert.equal(already.url, `${depUrl}?t=gen7`);

        // No token on the parent → untouched.
        const plainParent = pathToFileURL(path.join(dist, 'token-entry.mjs')).href;
        const untouched = decorateDevTokenResult(state, './dep.mjs', plainParent, { url: depUrl });
        assert.equal(untouched.url, depUrl);
    } finally {
        rmSync(root, { recursive: true, force: true });
    }
});

test('async loader worker reproduces resolve, JSON load and token propagation', async () => {
    const { root, dist, project } = fixture();
    try {
        const loader = pathToFileURL(
            path.resolve(here, '../../../vmz-runtime/src/host/serve/legacy-loader.ts'),
        ).href;
        const appState = createAppResolveState(project, dist);
        const tokenState = createDevTokenState(dist);
        register(`${loader}?vmz-hook=app-${Date.now()}`, import.meta.url, { data: appState });
        register(`${loader}?vmz-hook=token-${Date.now()}`, import.meta.url, { data: tokenState });

        const app = await import(pathToFileURL(path.join(dist, 'app.mjs')).href);
        assert.deepEqual(app.result, { answer: 42, hello: 'world' });

        const tokenMod = await import(`${pathToFileURL(path.join(dist, 'token-entry.mjs')).href}?t=gen9`);
        assert.match(String(tokenMod.depUrl), /\?t=gen9$/);
    } finally {
        rmSync(root, { recursive: true, force: true });
    }
});
