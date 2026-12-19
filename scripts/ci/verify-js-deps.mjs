/**
 * JavaScript runtime dependency closure gate.
 *
 * Every publishable CDN/npm VMZ package (non-private workspace manifests under
 * `packages/`) must keep its runtime dependency closure clean:
 * - `dependencies` / `optionalDependencies` may only reference workspace packages
 *   (`@vmz/*`, `@doki-land/*`, `vmz`) plus explicitly recorded debt.
 * - Third-party engines that official adapter plugins map (editors, diagrams,
 *   highlighters, math typesetters) belong in `peerDependencies`, listed in one
 *   explicit interop allowlist — never bundled as hidden runtime dependencies.
 * - Libraries already cleared from the product closure (`linkedom`,
 *   `markdown-it`, `puppeteer-core`, ...) must not be re-added anywhere.
 *
 * Usage:
 *   node scripts/ci/verify-js-deps.mjs
 */

import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..');

/** Internal workspace specifiers (workspace:* links, private packages). */
const INTERNAL_PACKAGE = /^(@vmz|@doki-land|@vmz-examples)\//;
const INTERNAL_NAMES = new Set(['vmz']);

/** Third-party libraries cleared from VMZ; re-adding them as runtime deps fails. */
export const REMOVED_THIRD_PARTY = [
    'linkedom',
    'markdown-it',
    'puppeteer-core',
    'jiti',
    'tsx',
    'ts-node',
    'jsdom',
];

/**
 * Runtime third-party debt still awaiting removal. Each entry records its
 * package owner and the removal path; any name not listed here is rejected.
 */
export const ALLOWED_RUNTIME_DEBT = new Map([
    [
        'katex',
        {
            packages: ['@vmz/plugin-katex'],
            owner: 'E:math-plugin',
            removal: 'Move to peer-only external-engine adapter or bind an in-tree TeX engine',
        },
    ],
]);

/**
 * External product engines that official adapter plugins may require through
 * `peerDependencies` (user-installed, never bundled by the product closure).
 */
export const INTEROP_PEERS = new Set([
    '@codemirror/state',
    '@codemirror/view',
    '@iconify/utils',
    '@mathjax/src',
    '@shikijs/langs',
    '@shikijs/themes',
    'codemirror',
    'echarts',
    'katex',
    'mermaid',
    'monaco-editor',
    'shiki',
]);

/** Evaluates publishable package manifests; manifests are `{ dir, manifest }` records. */
export function evaluateJsDependencies(manifests) {
    const errors = [];
    const runtimeDebt = new Set();
    const peersUsed = new Set();
    let publishable = 0;

    for (const entry of manifests) {
        const pkg = entry?.manifest ?? entry;
        if (!pkg || pkg.private === true) continue;
        publishable += 1;
        const name = String(pkg.name || entry?.dir || '<unnamed>');

        const runtimeDeps = {
            dependencies: pkg.dependencies ?? {},
            optionalDependencies: pkg.optionalDependencies ?? {},
        };
        for (const [section, deps] of Object.entries(runtimeDeps)) {
            for (const dep of Object.keys(deps)) {
                if (INTERNAL_PACKAGE.test(dep) || INTERNAL_NAMES.has(dep)) continue;
                const where = `${name}: ${section}`;
                if (REMOVED_THIRD_PARTY.includes(dep)) {
                    errors.push(`${where}: cleared third-party dependency re-added: ${dep}`);
                    continue;
                }
                const debt = ALLOWED_RUNTIME_DEBT.get(dep);
                if (!debt) {
                    errors.push(`${where}: new third-party runtime dependency not in allowlist: ${dep}`);
                    continue;
                }
                if (!debt.packages.includes(name)) {
                    errors.push(
                        `${where}: third-party runtime dependency ${dep} is debt owned by ${debt.owner} and allowed only in ${debt.packages.join(', ')}`,
                    );
                    continue;
                }
                runtimeDebt.add(dep);
            }
        }

        for (const dep of Object.keys(pkg.peerDependencies ?? {})) {
            if (INTERNAL_PACKAGE.test(dep) || INTERNAL_NAMES.has(dep) || dep === 'typescript') continue;
            if (REMOVED_THIRD_PARTY.includes(dep)) {
                errors.push(`${name}: cleared third-party dependency declared as peer: ${dep}`);
                continue;
            }
            if (!INTEROP_PEERS.has(dep)) {
                errors.push(`${name}: peerDependency not in the interop allowlist: ${dep}`);
                continue;
            }
            peersUsed.add(dep);
        }
    }

    return {
        ok: errors.length === 0,
        errors,
        publishable,
        runtimeDebt: [...runtimeDebt].sort(),
        peers: [...peersUsed].sort(),
    };
}

/** Collects non-private workspace package manifests under `packages/`. */
export function loadPublishableManifests(root = ROOT) {
    const manifests = [];
    const packagesRoot = path.join(root, 'packages');
    const visit = (dir) => {
        let entries;
        try {
            entries = fs.readdirSync(dir, { withFileTypes: true });
        } catch {
            return;
        }
        for (const entry of entries) {
            if (!entry.isDirectory()) continue;
            if (['node_modules', 'dist', '.cache', 'target', 'tests', 'examples', 'homepage'].includes(entry.name)) {
                continue;
            }
            const child = path.join(dir, entry.name);
            const manifestPath = path.join(child, 'package.json');
            if (fs.existsSync(manifestPath)) {
                let manifest;
                try {
                    manifest = JSON.parse(fs.readFileSync(manifestPath, 'utf8'));
                } catch (error) {
                    manifests.push({
                        dir: child,
                        manifest: {
                            name: `${path.relative(root, child)} (invalid package.json)`,
                            private: false,
                            dependencies: {},
                        },
                    });
                    continue;
                }
                manifests.push({ dir: child, manifest });
            }
            visit(child);
        }
    };
    visit(packagesRoot);
    return manifests;
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
    const result = evaluateJsDependencies(loadPublishableManifests(ROOT));
    if (!result.ok) {
        for (const error of result.errors) console.error(`verify-js-deps: ${error}`);
        console.error(`verify-js-deps: ${result.errors.length} violation(s)`);
        process.exit(1);
    }
    console.log(
        `verify-js-deps: ${result.publishable} publishable packages; ${result.runtimeDebt.length} allowed runtime debt entries; ${result.peers.length} interop peers`,
    );
    if (result.runtimeDebt.length > 0) {
        for (const name of result.runtimeDebt) {
            const debt = ALLOWED_RUNTIME_DEBT.get(name);
            console.log(`  debt: ${name} (${debt.owner}: ${debt.removal})`);
        }
    }
}
