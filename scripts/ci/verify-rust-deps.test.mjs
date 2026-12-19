/**
 * Fixtures for the Rust third-party dependency allowlist gate.
 */

import assert from 'node:assert/strict';
import { test } from 'node:test';
import { evaluateRustDependencies } from './verify-rust-deps.mjs';

const REGISTRY = 'registry+https://github.com/rust-lang/crates.io-index';

function metadataWith(dependencies) {
    return {
        workspace_members: ['vmz-a'],
        packages: [
            {
                id: 'vmz-a',
                name: 'vmz-a',
                dependencies: [
                    { name: 'vmz-b', source: null },
                    { name: 'data-text-core', source: 'git+https://github.com/oovm/rust-boost?rev=x' },
                    ...dependencies,
                ],
            },
        ],
    };
}

test('allowlisted and internal dependencies pass', () => {
    const result = evaluateRustDependencies(metadataWith([{ name: 'serde', source: REGISTRY }]));
    assert.equal(result.ok, true);
    assert.deepEqual(result.used, ['serde']);
});

test('a new third-party dependency is rejected with package and source', () => {
    const result = evaluateRustDependencies(metadataWith([{ name: 'anyhow', source: REGISTRY }]));
    assert.equal(result.ok, false);
    assert.match(result.errors[0], /vmz-a: new third-party dependency not in allowlist: anyhow/);
});

test('cleared third-party dependencies cannot be re-added', () => {
    for (const name of ['editorconfig', 'json5', 'resvg', 'sha2', 'tailwind-css', 'thiserror', 'clap', 'tokio', 'yaml_serde']) {
        const result = evaluateRustDependencies(metadataWith([{ name, source: REGISTRY }]));
        assert.equal(result.ok, false, name);
        assert.match(result.errors[0], new RegExp(`cleared third-party dependency re-added: ${name}`));
    }
});
