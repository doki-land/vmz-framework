/**
 * Run vmz package node:test suite (TypeScript under tests/unit/).
 */
import { spawnSync } from 'node:child_process';
import path from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const here = path.dirname(fileURLToPath(import.meta.url));
const root = path.resolve(here, '../../../..');
const resolveHook = pathToFileURL(path.join(root, 'scripts/test/resolve-ts-from-js.mjs')).href;
const files = [
    'workspace.test.ts',
    'affected.test.ts',
    'html-binding.test.ts',
    'ssr-control-value.test.ts',
    'each-shared-binding-flush.test.ts',
    'write-barrier-root-guard.test.ts',
    'write-barrier-path-args.test.ts',
    'cli-host.test.ts',
    'dev-watch-roots.test.ts',
    'invocation.test.ts',
    'plugin.test.ts',
    'plugin-surface.test.ts',
    'config-host.test.ts',
    'config-compile.test.ts',
    'dev-module-hooks.test.ts',
    'init-design.test.ts',
    'wechat-packaging.test.ts',
    'dev-config-restart.test.ts',
    'port.test.ts',
    'delivery-profile.test.ts',
    'test-delivery-static-html.test.ts',
    'locale-import-rewrite.test.ts',
    'layout-slot-inject.test.ts',
    'hydrate-route-page.test.ts',
    'slot-fragment-anchor.test.ts',
    'named-slot-projection.test.ts',
    'rowkernel-ssr.test.ts',
    'locale-none-host.test.ts',
    'diag-locale-catalog.test.ts',
    'pack-native-contract.test.ts',
    'pack-delivery-native.test.ts',
    'serve-pack-entry.test.ts',
    'cdn-policy-redirects.test.ts',
    'static-cleanup.test.ts',
    'format-scope.test.ts',
    'conformance-registry.test.ts',
].map((f) => path.join(here, 'unit', f));

const r = spawnSync(process.execPath, ['--import', resolveHook, '--test', '--experimental-strip-types', ...files], {
    stdio: 'inherit',
    cwd: path.join(here, '..'),
});
process.exit(r.status ?? 1);
