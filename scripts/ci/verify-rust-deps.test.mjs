/**
 * Fixtures for the Rust third-party dependency gate.
 */

import assert from 'node:assert/strict';
import { test } from 'node:test';
import { evaluateRustDependencies, buildBaseline, TARGET_PROFILES } from './verify-rust-deps.mjs';

const REGISTRY = 'registry+https://github.com/rust-lang/crates.io-index';
const BOOST_PINNED = 'git+https://github.com/oovm/rust-boost?rev=dbe77e10c92ba79bb9ca1dc13ee3783c543023dd#dbe77e10c92ba79bb9ca1dc13ee3783c543023dd';
const BOOST_BRANCH = 'git+https://github.com/oovm/rust-boost?branch=dev#dbe77e10c92ba79bb9ca1dc13ee3783c543023dd';
const IRIS_PINNED = 'git+https://github.com/voml/iris-orm.git?rev=4c774dea3d81ea2e18d101cd7fba18463f345f07#4c774dea3d81ea2e18d101cd7fba18463f345f07';

function pkg(id, name, { version = '1.0.0', source = null, dependencies = [], targets = [], manifest_path = '' } = {}) {
    return { id, name, version, source, dependencies, targets, manifest_path };
}

function dep(name, { source = null, path = undefined, kind = null, optional = false, target = null } = {}) {
    return { name, source, req: '*', kind, optional, uses_default_features: true, features: [], target, rename: null, ...(path ? { path } : {}) };
}

function node(id, deps = []) {
    return {
        id,
        deps: deps.map(([pkgId, kinds = [{ kind: null, target: null }]]) => ({ name: pkgId, pkg: pkgId, dep_kinds: kinds })),
    };
}

const WORKSPACE_ROOT = 'E:/vmz 全栈开发/vmz-framework';
const INTERNAL_ROOTS = [
    { repo: 'boost', path: 'E:/vmz 全栈开发/boost.rs' },
    { repo: 'boost', path: 'E:/vmz 全栈开发/rust-boost' },
];

function baseMetadata({ memberDeps = [], extraPackages = [], extraNodes = [], edges = [], baseline = { packages: {} } } = {}) {
    const packages = [
        pkg('vmz-a', 'vmz-a', { dependencies: memberDeps, manifest_path: `${WORKSPACE_ROOT}/packages/a/Cargo.toml` }),
        ...extraPackages,
    ];
    const resolveNodes = [node('vmz-a', edges), ...extraNodes];
    return {
        workspace_members: ['vmz-a'],
        packages,
        resolve: { nodes: resolveNodes },
    };
}

function evaluate(metadata, baseline) {
    const result = evaluateRustDependencies(metadata, {
        workspaceRoot: WORKSPACE_ROOT,
        internalRoots: INTERNAL_ROOTS,
        baseline: baseline ?? { packages: {} },
    });
    return result;
}

test('allowlisted, workspace and pinned Boost dependencies pass', () => {
    const metadata = baseMetadata({
        memberDeps: [
            dep('vmz-b', { path: 'packages/b' }),
            dep('serde', { source: REGISTRY }),
            dep('boost-crypto', { source: BOOST_PINNED }),
        ],
        extraPackages: [
            pkg('vmz-b', 'vmz-b', { manifest_path: `${WORKSPACE_ROOT}/packages/b/Cargo.toml` }),
            pkg('boost-crypto', 'boost-crypto', { source: BOOST_PINNED }),
        ],
        extraNodes: [node('vmz-b'), node('boost-crypto')],
        edges: [['vmz-b'], ['serde@1'], ['boost-crypto']],
    });
    const result = evaluate(metadata, { packages: { serde: { sources: ['crates.io'] } } });
    assert.equal(result.ok, true, result.errors.join('\n'));
    assert.deepEqual(result.used, ['serde']);
});

test('a new third-party direct dependency is rejected', () => {
    const metadata = baseMetadata({ memberDeps: [dep('anyhow', { source: REGISTRY })] });
    const result = evaluate(metadata);
    assert.equal(result.ok, false);
    assert.match(result.errors[0], /vmz-a -> anyhow: new third-party dependency not in allowlist/);
});

test('same-prefix package from crates.io is not trusted as internal', () => {
    const metadata = baseMetadata({ memberDeps: [dep('boost-evil', { source: REGISTRY })] });
    const result = evaluate(metadata);
    assert.equal(result.ok, false);
    assert.match(result.errors[0], /vmz-a -> boost-evil: new third-party dependency not in allowlist \(crates\.io\)/);
});

test('cross-repo path dependency outside workspace and internal roots is rejected', () => {
    const metadata = baseMetadata({ memberDeps: [dep('other-lib', { path: 'E:/elsewhere/other-lib' })] });
    const result = evaluate(metadata);
    assert.equal(result.ok, false);
    assert.match(result.errors[0], /vmz-a -> other-lib: external path dependency outside workspace\/internal roots/);
});

test('Boost git dependency without a fixed rev is rejected', () => {
    const metadata = baseMetadata({ memberDeps: [dep('boost-crypto', { source: BOOST_BRANCH })] });
    const result = evaluate(metadata);
    assert.equal(result.ok, false);
    assert.match(result.errors[0], /internal git dependency must use a fixed 40-hex rev/);
});

test('cleared third-party dependencies cannot be re-added directly', () => {
    for (const name of ['editorconfig', 'json5', 'resvg', 'sasso', 'sha2', 'tailwind', 'tailwind-css', 'thiserror', 'clap', 'tokio', 'yaml_serde']) {
        const metadata = baseMetadata({ memberDeps: [dep(name, { source: REGISTRY })] });
        const result = evaluate(metadata);
        assert.equal(result.ok, false, name);
        assert.match(result.errors[0], new RegExp(`cleared third-party dependency re-added`));
    }
});

test('new transitive dependency is rejected with its introduction chain', () => {
    const metadata = baseMetadata({
        memberDeps: [dep('boost-crypto', { source: BOOST_PINNED })],
        extraPackages: [
            pkg('boost-crypto', 'boost-crypto', { source: BOOST_PINNED }),
            pkg('newcrate', 'newcrate', { source: REGISTRY }),
        ],
        extraNodes: [node('boost-crypto', [['newcrate']]), node('newcrate')],
        edges: [['boost-crypto']],
    });
    const result = evaluate(metadata, { packages: {} });
    assert.equal(result.ok, false);
    assert.match(result.errors[0], /new transitive dependency: newcrate@1\.0\.0 introduced by vmz-a -> boost-crypto -> newcrate/);
});

test('ARM64-only edge reports only the arm64 targets', () => {
    const metadata = baseMetadata({
        memberDeps: [dep('boost-crypto', { source: BOOST_PINNED })],
        extraPackages: [
            pkg('boost-crypto', 'boost-crypto', { source: BOOST_PINNED }),
            pkg('armcrate', 'armcrate', { source: REGISTRY }),
        ],
        extraNodes: [
            node('boost-crypto', [['armcrate', [{ kind: null, target: 'cfg(target_arch = "aarch64")' }]]]),
            node('armcrate'),
        ],
        edges: [['boost-crypto']],
    });
    const result = evaluate(metadata, { packages: {} });
    assert.equal(result.ok, false);
    assert.match(result.errors[0], /armcrate@1\.0\.0/);
    assert.match(result.errors[0], /linux-arm64-gnu/);
    assert.match(result.errors[0], /macos-arm64/);
    assert.doesNotMatch(result.errors[0], /linux-x64-gnu/);
    assert.ok(result.report.targets['linux-arm64-gnu'].normal.some((entry) => entry.startsWith('armcrate@')));
    assert.ok(!result.report.targets['linux-x64-gnu'].normal.some((entry) => entry.startsWith('armcrate@')));
});

test('proc-macro crates and their closure are reported as host macros, not runtime', () => {
    const metadata = baseMetadata({
        memberDeps: [
            dep('serde', { source: REGISTRY }),
            dep('boost-crypto', { source: BOOST_PINNED }),
        ],
        extraPackages: [
            pkg('serde', 'serde', { source: REGISTRY, targets: [{ kind: ['proc-macro'], name: 'serde_macro' }] }),
            pkg('syn', 'syn', { source: REGISTRY }),
            pkg('boost-crypto', 'boost-crypto', { source: BOOST_PINNED }),
            pkg('runtimecrate', 'runtimecrate', { source: REGISTRY }),
        ],
        extraNodes: [
            node('serde', [['syn']]),
            node('syn'),
            node('boost-crypto', [['runtimecrate']]),
            node('runtimecrate'),
        ],
        edges: [['serde'], ['boost-crypto']],
    });
    const baseline = {
        packages: {
            syn: { sources: ['crates.io'] },
            runtimecrate: { sources: ['crates.io'] },
            serde: { sources: ['crates.io'] },
        },
    };
    const result = evaluate(metadata, baseline);
    assert.equal(result.ok, true, result.errors.join('\n'));
    const report = result.report.targets['linux-x64-gnu'];
    assert.ok(report.hostMacro.some((entry) => entry.startsWith('serde@')));
    assert.ok(report.hostMacro.some((entry) => entry.startsWith('syn@')));
    assert.ok(!report.normal.some((entry) => entry.startsWith('syn@')));
    assert.ok(report.normal.some((entry) => entry.startsWith('runtimecrate@')));
});

test('binding infrastructure git dependency is pinned and excluded from third-party debt', () => {
    const pinned = 'git+https://github.com/oovm/boost-binding.rs?rev=6c7972d506afd4e9ae0dd48ea92bf07ff11ab4fe#6c7972d506afd4e9ae0dd48ea92bf07ff11ab4fe';
    const metadata = baseMetadata({
        memberDeps: [dep('binding-node', { source: pinned })],
        extraPackages: [pkg('binding-node', 'binding-node', { source: pinned })],
        extraNodes: [node('binding-node')],
        edges: [['binding-node']],
    });
    const result = evaluate(metadata, { packages: {} });
    assert.equal(result.ok, true, result.errors.join('\n'));
    const unpinnedMetadata = baseMetadata({
        memberDeps: [dep('binding-node', { source: 'git+https://github.com/oovm/boost-binding.rs?branch=dev#abcdef' })],
    });
    const unpinned = evaluate(unpinnedMetadata, { packages: {} });
    assert.equal(unpinned.ok, false);
    assert.match(unpinned.errors.join('\n'), /internal git dependency must use a fixed 40-hex rev/);
});

test('same package name from a different source is rejected', () => {
    const metadata = baseMetadata({
        memberDeps: [dep('boost-crypto', { source: BOOST_PINNED })],
        extraPackages: [
            pkg('boost-crypto', 'boost-crypto', { source: BOOST_PINNED }),
            pkg('compat', 'compat', { source: REGISTRY }),
        ],
        extraNodes: [node('boost-crypto', [['compat']]), node('compat')],
        edges: [['boost-crypto']],
    });
    const result = evaluate(metadata, { packages: { compat: { sources: ['https://github.com/other/compat'] } } });
    assert.equal(result.ok, false);
    assert.match(result.errors[0], /dependency source changed: compat@1\.0\.0 expected https:\/\/github\.com\/other\/compat but got crates\.io/);
});

test('internal non-Boost git dependency is only allowed when explicitly allowlisted and pinned', () => {
    const allowed = baseMetadata({ memberDeps: [dep('iris-generator', { source: IRIS_PINNED })] });
    assert.equal(evaluate(allowed).ok, true);
    const unpinned = baseMetadata({ memberDeps: [dep('iris-generator', { source: 'git+https://github.com/voml/iris-orm.git?branch=dev#abc' })] });
    assert.equal(evaluate(unpinned).ok, false);
    const newInternal = baseMetadata({ memberDeps: [dep('vos-types', { source: IRIS_PINNED })] });
    assert.equal(evaluate(newInternal).ok, false);
    assert.match(evaluate(newInternal).errors[0], /new third-party dependency not in allowlist/);
});

test('baseline builder records owners by entry group', () => {
    const metadata = baseMetadata({
        memberDeps: [dep('boost-crypto', { source: BOOST_PINNED })],
        extraPackages: [
            pkg('boost-crypto', 'boost-crypto', { source: BOOST_PINNED }),
            pkg('cipher', 'cipher', { source: REGISTRY }),
        ],
        extraNodes: [node('boost-crypto', [['cipher']]), node('cipher')],
        edges: [['boost-crypto']],
    });
    const baseline = buildBaseline(metadata, { workspaceRoot: WORKSPACE_ROOT, internalRoots: INTERNAL_ROOTS, targets: TARGET_PROFILES });
    assert.deepEqual(baseline.packages.cipher.sources, ['crates.io']);
    assert.deepEqual(baseline.packages.cipher.owners, ['C1:boost-upgrade']);
});
