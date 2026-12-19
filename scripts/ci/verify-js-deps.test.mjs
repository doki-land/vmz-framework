/**
 * Fixtures for the JavaScript runtime dependency closure gate.
 */

import assert from 'node:assert/strict';
import { test } from 'node:test';
import { evaluateJsDependencies, REMOVED_THIRD_PARTY } from './verify-js-deps.mjs';

function pkg(name, extra = {}) {
    return { manifest: { name, private: false, ...extra } };
}

test('workspace-only runtime packages pass', () => {
    const result = evaluateJsDependencies([
        pkg('@vmz/core', { dependencies: {} }),
        pkg('@vmz/test', { dependencies: { '@vmz/core': 'workspace:*', '@vmz/protocol': 'workspace:*' } }),
        pkg('vmz', {
            dependencies: { '@vmz/core': 'workspace:*' },
            peerDependencies: { '@vmz/plugin-markdown-it': 'workspace:*', typescript: '^5' },
        }),
    ]);
    assert.equal(result.ok, true, JSON.stringify(result.errors));
    assert.equal(result.publishable, 3);
    assert.deepEqual(result.runtimeDebt, []);
});

test('private packages are outside the product closure', () => {
    const result = evaluateJsDependencies([
        pkg('@vmz/private-tool', { private: true, dependencies: { someThirdParty: '1.0.0' } }),
    ]);
    assert.equal(result.ok, true);
    assert.equal(result.publishable, 0);
});

test('a new third-party runtime dependency is rejected', () => {
    const result = evaluateJsDependencies([pkg('@vmz/core', { dependencies: { anyhow: '1.0.0' } })]);
    assert.equal(result.ok, false);
    assert.match(result.errors[0], /@vmz\/core: dependencies: new third-party runtime dependency not in allowlist: anyhow/);
});

test('cleared third-party libraries cannot be re-added as runtime dependencies', () => {
    for (const dep of REMOVED_THIRD_PARTY) {
        const result = evaluateJsDependencies([pkg('@vmz/core', { dependencies: { [dep]: '1.0.0' } })]);
        assert.equal(result.ok, false, dep);
        assert.match(result.errors[0], new RegExp(`cleared third-party dependency re-added: ${dep}`));
    }
});

test('the shipped product closure carries no runtime debt', () => {
    const result = evaluateJsDependencies([
        pkg('@vmz/plugin-katex', { dependencies: { katex: '0.18.4' } }),
    ]);
    assert.equal(result.ok, false);
    assert.match(result.errors[0], /new third-party runtime dependency not in allowlist: katex/);
});

test('an explicit debt allowlist only accepts its owning package', () => {
    const allowedDebt = new Map([
        ['katex', { packages: ['@vmz/plugin-katex'], owner: 'E:math-plugin', removal: 'peer-only' }],
    ]);
    const allowed = evaluateJsDependencies(
        [pkg('@vmz/plugin-katex', { dependencies: { katex: '0.18.4' }, peerDependencies: { katex: '>=0.16' } })],
        { allowedDebt },
    );
    assert.equal(allowed.ok, true, JSON.stringify(allowed.errors));
    assert.deepEqual(allowed.runtimeDebt, ['katex']);

    const misplaced = evaluateJsDependencies(
        [pkg('@vmz/core', { optionalDependencies: { katex: '0.18.4' } })],
        { allowedDebt },
    );
    assert.equal(misplaced.ok, false);
    assert.match(misplaced.errors[0], /debt owned by E:math-plugin/);
});

test('interop engines belong in peerDependencies and must be allowlisted', () => {
    const interop = evaluateJsDependencies([
        pkg('@vmz/plugin-katex', { peerDependencies: { katex: '>=0.16' } }),
        pkg('@vmz/plugin-mermaid', { peerDependencies: { mermaid: '>=11' } }),
        pkg('@vmz/plugin-codemirror', { peerDependencies: { codemirror: '^6' } }),
    ]);
    assert.equal(interop.ok, true, JSON.stringify(interop.errors));
    assert.deepEqual(interop.peers, ['codemirror', 'katex', 'mermaid']);

    const unknownPeer = evaluateJsDependencies([pkg('@vmz/plugin-x', { peerDependencies: { lodash: '^4' } })]);
    assert.equal(unknownPeer.ok, false);
    assert.match(unknownPeer.errors[0], /peerDependency not in the interop allowlist: lodash/);
});

test('cleared libraries cannot hide as optional or peer dependencies', () => {
    const optional = evaluateJsDependencies([pkg('@vmz/core', { optionalDependencies: { linkedom: '^0.18' } })]);
    assert.equal(optional.ok, false);
    assert.match(optional.errors[0], /cleared third-party dependency re-added: linkedom/);

    const peer = evaluateJsDependencies([pkg('@vmz/core', { peerDependencies: { 'markdown-it': '^14' } })]);
    assert.equal(peer.ok, false);
    assert.match(peer.errors[0], /cleared third-party dependency declared as peer: markdown-it/);
});
