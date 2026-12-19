/**
 * Rust third-party dependency allowlist gate.
 *
 * Reads `cargo metadata --locked --no-deps`, checks every workspace member's
 * direct third-party dependency against the explicit debt allowlist, and rejects
 * new external libraries (direct or git) before they can enter the publishable
 * native product closure.
 *
 * Usage:
 *   node scripts/ci/verify-rust-deps.mjs
 */

import { spawnSync } from 'node:child_process';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..');

/** Internal infrastructure crates (VMZ workspace + Boost family). */
export const INTERNAL_CRATE = /^(vmz-|boost-|data-text-|compiler-|odm-)/;

/**
 * Explicit third-party debt still awaiting removal (plan P3–P5).
 * Adding a name here requires a removal owner and acceptance case.
 */
export const ALLOWED_THIRD_PARTY = new Set([
    'editorconfig',
    'iris-generator',
    'json5',
    'napi',
    'napi-build',
    'napi-derive',
    'resvg',
    'sasso',
    'schemars',
    'serde',
    'serde_json',
    'tailwind',
    'tailwind-css',
    'yaml_serde',
]);

/** Deps already cleared by this branch: re-adding them must fail. */
export const REMOVED_THIRD_PARTY = ['clap', 'sha2', 'thiserror', 'tokio'];

/** Evaluates cargo metadata for direct external dependencies of workspace members. */
export function evaluateRustDependencies(metadata) {
    const errors = [];
    const used = new Set();
    const members = new Set(metadata.workspace_members ?? metadata.packages.map((pkg) => pkg.id));
    for (const pkg of metadata.packages ?? []) {
        if (!members.has(pkg.id)) continue;
        for (const dep of pkg.dependencies ?? []) {
            const external = dep.source !== null && dep.source !== undefined;
            if (!external) continue;
            if (INTERNAL_CRATE.test(dep.name)) continue;
            if (REMOVED_THIRD_PARTY.includes(dep.name)) {
                errors.push(`${pkg.name}: cleared third-party dependency re-added: ${dep.name}`);
                continue;
            }
            if (!ALLOWED_THIRD_PARTY.has(dep.name)) {
                errors.push(`${pkg.name}: new third-party dependency not in allowlist: ${dep.name} (${dep.source})`);
                continue;
            }
            used.add(dep.name);
        }
    }
    return { ok: errors.length === 0, errors, used: [...used].sort() };
}

function loadMetadata(root) {
    const result = spawnSync('cargo', ['metadata', '--locked', '--no-deps', '--format-version', '1'], {
        cwd: root,
        encoding: 'utf8',
        maxBuffer: 64 * 1024 * 1024,
    });
    if (result.error) throw result.error;
    if (result.status !== 0) {
        throw new Error(`cargo metadata failed: ${(result.stderr || '').trim().split('\n').slice(-4).join(' | ')}`);
    }
    return JSON.parse(result.stdout);
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
    const result = evaluateRustDependencies(loadMetadata(ROOT));
    if (!result.ok) {
        for (const error of result.errors) console.error(`verify-rust-deps: ${error}`);
        process.exit(1);
    }
    const stale = [...ALLOWED_THIRD_PARTY].filter((name) => !result.used.includes(name));
    console.log(`verify-rust-deps: ${result.used.length} allowed third-party direct dependencies`);
    if (stale.length > 0) console.log(`  allowlist entries not currently referenced: ${stale.join(', ')}`);
}
