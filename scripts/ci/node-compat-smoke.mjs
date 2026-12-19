/**
 * Published Node compatibility smoke.
 *
 * Runs the real CLI under the current `process.execPath` (Node 18.20.8 /
 * 20.19.6 / 22.14.0 / 24.x in CI): TypeScript `vmz.config.ts` + TS helper +
 * adjacent resource read (`import.meta.url` / `import.meta.dirname`), `build`,
 * and `serve` SSR HTML. The same compiled JS and native addon must work on every
 * supported Node line without experimental flags or TypeScript runtimes.
 *
 * Usage:
 *   node scripts/ci/node-compat-smoke.mjs
 *   VMZ_NATIVE_NODE=/abs/path/vmz.linux-x64-gnu.node node scripts/ci/node-compat-smoke.mjs
 */

import { spawn, spawnSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..');
const CLI = path.join(ROOT, 'packages', 'runtimes', 'vmz', 'bin', 'vmz.js');

function fail(message) {
    console.error(`node-compat-smoke FAIL [node ${process.versions.node}]: ${message}`);
    process.exit(1);
}

if (!fs.existsSync(CLI)) fail(`missing CLI entry ${CLI}`);

const fixture = fs.mkdtempSync(path.join(os.tmpdir(), 'vmz-node-compat-'));
try {
    fs.mkdirSync(path.join(fixture, 'src', 'pages'), { recursive: true });
    fs.writeFileSync(
        path.join(fixture, 'package.json'),
        JSON.stringify({ name: 'vmz-node-compat-smoke', private: true, type: 'module' }),
    );
    fs.writeFileSync(path.join(fixture, 'config-adjacent.json'), JSON.stringify({ id: 'compat-ok' }));
    fs.writeFileSync(
        path.join(fixture, 'config-helper.ts'),
        [
            "import { readFileSync } from 'node:fs';",
            "import path from 'node:path';",
            'export interface HelperOptions { suffix: string }',
            'export function configId(): string {',
            "  const data = JSON.parse(readFileSync(new URL('./config-adjacent.json', import.meta.url), 'utf8'));",
            "  const copy = JSON.parse(readFileSync(path.join(import.meta.dirname, 'config-adjacent.json'), 'utf8'));",
            "  return `${data.id}:${copy.id}`;",
            '}',
            '',
        ].join('\n'),
    );
    fs.writeFileSync(
        path.join(fixture, 'vmz.config.ts'),
        [
            "import type { HelperOptions } from './config-helper.ts';",
            "import { configId } from './config-helper.ts';",
            "const opts: HelperOptions = { suffix: 'ok' };",
            "export default { application: { id: opts.suffix === 'ok' ? configId() : 'bad' } };",
            '',
        ].join('\n'),
    );
    fs.writeFileSync(
        path.join(fixture, 'src', 'Application.vmz'),
        '<template>\n    <slot />\n</template>\n<script client>\nexport default class Application {}\n</script>\n',
    );
    fs.writeFileSync(
        path.join(fixture, 'src', 'pages', 'index.vmz'),
        '<template>\n    <main>node compat smoke</main>\n</template>\n<script client>\nexport default class IndexPage {}\n</script>\n',
    );

    const env = { ...process.env };

    const version = spawnSync(process.execPath, [CLI, '--version'], { cwd: fixture, env, encoding: 'utf8' });
    if (version.status !== 0) fail(`vmz --version exited ${version.status}: ${version.stderr || version.stdout}`);

    const build = spawnSync(process.execPath, [CLI, 'build', '.'], { cwd: fixture, env, encoding: 'utf8', timeout: 180_000 });
    if (build.status !== 0) {
        fail(`vmz build exited ${build.status}:\n${(build.stdout || '').slice(-2000)}\n${(build.stderr || '').slice(-2000)}`);
    }
    const deployment = path.join(fixture, 'dist', 'web-ssr', 'vmz-deployment.json');
    if (!fs.existsSync(deployment)) fail(`build did not emit ${deployment}`);

    const port = 4600 + Math.floor(Math.random() * 300);
    const child = spawn(process.execPath, [CLI, 'serve', '.', '--port', String(port)], {
        cwd: fixture,
        env,
        stdio: ['ignore', 'pipe', 'pipe'],
    });
    let stdout = '';
    let stderr = '';
    child.stdout.on('data', (chunk) => {
        stdout += String(chunk);
    });
    child.stderr.on('data', (chunk) => {
        stderr += String(chunk);
    });

    let response = null;
    try {
        const deadline = Date.now() + 20_000;
        while (Date.now() < deadline) {
            if (child.exitCode !== null) break;
            try {
                const res = await fetch(`http://127.0.0.1:${port}/`);
                const body = await res.text();
                response = { status: res.status, body };
                break;
            } catch {
                await new Promise((resolve) => setTimeout(resolve, 250));
            }
        }
        if (!response) fail(`serve did not answer on ${port}\nstdout:\n${stdout.slice(-1500)}\nstderr:\n${stderr.slice(-1500)}`);
        if (response.status !== 200) fail(`serve responded ${response.status}`);
        if (!response.body.includes('node compat smoke')) fail(`SSR HTML missing page content: ${response.body.slice(0, 400)}`);
    } finally {
        if (child.exitCode === null) {
            try {
                child.kill();
            } catch {
                /* already gone */
            }
            await new Promise((resolve) => setTimeout(resolve, 200));
            if (child.exitCode === null) {
                try {
                    child.kill('SIGKILL');
                } catch {
                    /* already gone */
                }
            }
        }
        // Best-effort cleanup; Windows can briefly hold handles after kill.
        try {
            fs.rmSync(fixture, { recursive: true, force: true });
        } catch {
            /* temp dir cleanup is not a gate */
        }
    }

    console.log(`node-compat-smoke PASS: node ${process.versions.node} build + serve SSR`);
} catch (error) {
    try {
        fs.rmSync(fixture, { recursive: true, force: true });
    } catch {
        /* ignore */
    }
    fail(error instanceof Error ? error.stack || error.message : String(error));
}
