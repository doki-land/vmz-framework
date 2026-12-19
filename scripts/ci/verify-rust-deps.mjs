/**
 * Rust third-party dependency gate.
 *
 * Replaces the old name-prefix trust with explicit provenance:
 *  - workspace members are identified by `workspace_members` ids;
 *  - Boost crates are identified by repository URL plus a fixed 40-hex `rev`;
 *  - sibling internal repositories are identified by repository URL (and must
 *    also carry a fixed rev when declared directly);
 *  - path dependencies are only internal when they resolve inside the
 *    workspace or one of the known internal roots.
 *
 * It checks both the direct declarations of every workspace member and the
 * resolved dependency graph of the six shipping targets (normal, host macro,
 * build, dev and optional declarations). Every non-Boost external package in
 * the resolved graph must be frozen in `rust-deps-baseline.json`; a new
 * package, a same-name package from another source or a cleared dependency
 * re-entering the graph fails with its introduction chain.
 *
 * Usage:
 *   node scripts/ci/verify-rust-deps.mjs
 *   node scripts/ci/verify-rust-deps.mjs --report <file.json>
 *   node scripts/ci/verify-rust-deps.mjs --update-baseline
 */

import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..');
const BASELINE_FILE = path.join(ROOT, 'scripts/ci/rust-deps-baseline.json');

/** Shipping targets matched by the acceptance matrix. */
export const TARGET_PROFILES = [
    {
        name: 'linux-x64-gnu',
        triple: 'x86_64-unknown-linux-gnu',
        cfg: {
            unix: true,
            windows: false,
            target_arch: 'x86_64',
            target_os: 'linux',
            target_env: 'gnu',
            target_family: 'unix',
            target_vendor: 'unknown',
            target_pointer_width: '64',
            target_endian: 'little',
            target_abi: '',
        },
    },
    {
        name: 'linux-arm64-gnu',
        triple: 'aarch64-unknown-linux-gnu',
        cfg: {
            unix: true,
            windows: false,
            target_arch: 'aarch64',
            target_os: 'linux',
            target_env: 'gnu',
            target_family: 'unix',
            target_vendor: 'unknown',
            target_pointer_width: '64',
            target_endian: 'little',
            target_abi: '',
        },
    },
    {
        name: 'windows-x64-msvc',
        triple: 'x86_64-pc-windows-msvc',
        cfg: {
            unix: false,
            windows: true,
            target_arch: 'x86_64',
            target_os: 'windows',
            target_env: 'msvc',
            target_family: 'windows',
            target_vendor: 'pc',
            target_pointer_width: '64',
            target_endian: 'little',
            target_abi: '',
        },
    },
    {
        name: 'windows-arm64-msvc',
        triple: 'aarch64-pc-windows-msvc',
        cfg: {
            unix: false,
            windows: true,
            target_arch: 'aarch64',
            target_os: 'windows',
            target_env: 'msvc',
            target_family: 'windows',
            target_vendor: 'pc',
            target_pointer_width: '64',
            target_endian: 'little',
            target_abi: '',
        },
    },
    {
        name: 'macos-x64',
        triple: 'x86_64-apple-darwin',
        cfg: {
            unix: true,
            windows: false,
            target_arch: 'x86_64',
            target_os: 'macos',
            target_env: '',
            target_family: 'unix',
            target_vendor: 'apple',
            target_pointer_width: '64',
            target_endian: 'little',
            target_abi: '',
        },
    },
    {
        name: 'macos-arm64',
        triple: 'aarch64-apple-darwin',
        cfg: {
            unix: true,
            windows: false,
            target_arch: 'aarch64',
            target_os: 'macos',
            target_env: '',
            target_family: 'unix',
            target_vendor: 'apple',
            target_pointer_width: '64',
            target_endian: 'little',
            target_abi: '',
        },
    },
];

const BOOST_REPO = 'https://github.com/oovm/rust-boost';

/** Internal GitHub repositories other than Boost (owned products with separate debt). */
export const INTERNAL_GIT_REPOS = {
    'https://github.com/oovm/rust-boost': { id: 'boost', allowedAsInfrastructure: true },
    'https://github.com/oovm/boost-binding.rs': { id: 'binding', allowedAsInfrastructure: true },
    'https://github.com/oovm/tailwind-rs': { id: 'tailwind', allowedAsInfrastructure: false },
    'https://github.com/voml/iris-orm': { id: 'iris', allowedAsInfrastructure: false },
    'https://github.com/voml/vos-language': { id: 'vos', allowedAsInfrastructure: false },
    'https://github.com/doki-land/dejavu-engine': { id: 'dejavu', allowedAsInfrastructure: false },
    'https://github.com/yggdrasil-language/oaks': { id: 'oaks', allowedAsInfrastructure: false },
};

/** Source ids used in the frozen baseline. */
export const CRATES_IO_SOURCE = 'crates.io';

/**
 * Explicit third-party debt still awaiting removal.
 * Adding a name here requires a removal owner and acceptance case.
 */
export const ALLOWED_THIRD_PARTY = new Set([
    'iris-generator',
    'schemars',
    'serde',
    'serde_json',
]);

/** Deps already cleared by this branch: re-adding them directly must fail. */
export const REMOVED_THIRD_PARTY = [
    'clap',
    'editorconfig',
    'json5',
    'napi',
    'napi-build',
    'napi-derive',
    'resvg',
    'sasso',
    'sha2',
    'tailwind',
    'tailwind-css',
    'thiserror',
    'tokio',
    'yaml_serde',
];

/** Debt owners attached to baseline entries by entry group. */
export const DEBT_OWNER_BY_GROUP = {
    boost: 'C1:boost-upgrade',
    iris: 'C2:iris-vos-dejavu',
    napi: 'E:binding',
    tailwind: 'D1:styles',
    serde: 'D2:data-protocol',
    other: 'unassigned',
};

const REV_PATTERN = /^[0-9a-f]{40}$/i;

function normalizeRepoUrl(url) {
    return url
        .replace(/^git\+/, '')
        .replace(/\.git$/i, '')
        .replace(/\/+$/, '');
}

/** Parses a cargo `source` string for git dependencies. */
export function parseGitSource(source) {
    if (typeof source !== 'string' || !source.startsWith('git+')) return null;
    const hashIndex = source.lastIndexOf('#');
    const hash = hashIndex >= 0 ? source.slice(hashIndex + 1) : null;
    const beforeHash = hashIndex >= 0 ? source.slice(0, hashIndex) : source;
    const queryIndex = beforeHash.indexOf('?');
    const url = queryIndex >= 0 ? beforeHash.slice(0, queryIndex) : beforeHash;
    const query = queryIndex >= 0 ? beforeHash.slice(queryIndex + 1) : '';
    const params = Object.fromEntries(
        query
            .split('&')
            .filter(Boolean)
            .map((pair) => {
                const eq = pair.indexOf('=');
                return eq >= 0 ? [pair.slice(0, eq), pair.slice(eq + 1)] : [pair, ''];
            }),
    );
    return { url: normalizeRepoUrl(url), rawUrl: url, rev: params.rev ?? null, branch: params.branch ?? null, tag: params.tag ?? null, hash };
}

function isUnder(targetPath, rootPath) {
    if (!targetPath || !rootPath) return false;
    const rel = path.relative(path.resolve(rootPath), path.resolve(targetPath));
    return rel === '' || (!rel.startsWith('..') && !path.isAbsolute(rel));
}

function tokenizeCfg(text) {
    const tokens = [];
    const re = /\s+|"([^"]*)"|([A-Za-z_][A-Za-z0-9_]*)|(-)|(,)|(\()|(\))|(=)/gy;
    let index = 0;
    while (index < text.length) {
        re.lastIndex = index;
        const match = re.exec(text);
        if (!match) {
            if (/\s/.test(text[index])) {
                index += 1;
                continue;
            }
            throw new Error(`unsupported cfg token at ${index} in ${text}`);
        }
        index = re.lastIndex;
        if (match[0].trim() === '') continue;
        if (match[1] !== undefined) tokens.push({ type: 'string', value: match[1] });
        else if (match[2] !== undefined) tokens.push({ type: 'ident', value: match[2] });
        else tokens.push({ type: match[0], value: match[0] });
    }
    return tokens;
}

function evaluateCfgPredicate(expr, cfg) {
    // Cargo allows bare target triples in dep_kinds.target.
    if (!expr.startsWith('cfg(')) return expr === cfg.triple;

    const inner = expr.slice(4, -1);
    const tokens = tokenizeCfg(inner);
    let cursor = 0;
    const peek = () => tokens[cursor];
    const next = () => tokens[cursor++];

    function parseExpr() {
        const token = next();
        if (!token) throw new Error(`unexpected end of cfg: ${expr}`);
        if (token.type === 'ident') {
            const name = token.value;
            if (peek()?.type === '(') {
                next();
                if (name === 'all' || name === 'any') {
                    const values = [];
                    while (peek() && peek().type !== ')') {
                        values.push(parseExpr());
                        if (peek()?.type === ',') next();
                    }
                    if (next()?.type !== ')') throw new Error(`unterminated ${name} in cfg: ${expr}`);
                    return name === 'all' ? values.every(Boolean) : values.some(Boolean);
                }
                if (name === 'not') {
                    const value = parseExpr();
                    if (next()?.type !== ')') throw new Error(`unterminated not in cfg: ${expr}`);
                    return !value;
                }
                throw new Error(`unknown cfg operator ${name} in ${expr}`);
            }
            if (peek()?.type === '=') {
                next();
                const valueToken = next();
                if (!valueToken || valueToken.type !== 'string') throw new Error(`cfg key without string value: ${expr}`);
                return cfg[name] === valueToken.value;
            }
            return Boolean(cfg[name]);
        }
        throw new Error(`unexpected cfg token ${token.value} in ${expr}`);
    }

    const result = parseExpr();
    return result;
}

/** Evaluates whether a `dep_kinds.target` expression matches a target triple. */
export function targetMatches(depTarget, profile) {
    if (depTarget === null || depTarget === undefined) return true;
    const cfg = profile.cfg ? { ...profile.cfg, triple: profile.triple } : profile;
    return evaluateCfgPredicate(depTarget, cfg);
}

/** Classifies a cargo package by provenance. */
export function classifyPackage(pkg, context) {
    const { workspaceIds, workspaceRoot, internalRoots } = context;
    if (workspaceIds.has(pkg.id)) return { kind: 'workspace', repo: 'vmz' };
    const source = pkg.source ?? null;
    if (source === null) {
        const manifest = pkg.manifest_path || pkg.path || '';
        const dir = manifest ? path.dirname(manifest) : '';
        if (dir && isUnder(dir, workspaceRoot)) return { kind: 'workspace-path', repo: 'vmz' };
        for (const root of internalRoots) {
            if (dir && isUnder(dir, root.path)) return { kind: 'internal-path', repo: root.repo, path: dir };
        }
        return { kind: 'external-path', source: `path:${dir}`, path: dir };
    }
    if (source.startsWith('registry+') || source.startsWith('sparse+')) {
        return { kind: 'registry', source: CRATES_IO_SOURCE };
    }
    const git = parseGitSource(source);
    if (git) {
        const repo = INTERNAL_GIT_REPOS[git.url];
        if (repo) {
            const fixed = REV_PATTERN.test(git.rev ?? '');
            return {
                kind: repo.allowedAsInfrastructure
                    ? repo.id === 'boost'
                        ? 'boost-git'
                        : 'binding-git'
                    : 'internal-git',
                repo: repo.id,
                url: git.url,
                fixed,
                rev: git.rev,
                branch: git.branch,
                hash: git.hash,
                source: `${git.url}`,
            };
        }
        return { kind: 'external-git', source: git.url, url: git.url, fixed: false, rev: git.rev, branch: git.branch, hash: git.hash };
    }
    return { kind: 'other', source };
}

/**
 * Checks direct declarations of every workspace member and builds the
 * six-target dependency report plus transitive baseline violations.
 *
 * `metadata` is the output of `cargo metadata --locked --format-version 1`.
 */
export function evaluateRustDependencies(metadata, options = {}) {
    const workspaceRoot = path.resolve(options.workspaceRoot ?? ROOT);
    const internalRoots = options.internalRoots ?? [
        { repo: 'boost', path: path.resolve(workspaceRoot, '../boost.rs') },
        { repo: 'boost', path: path.resolve(workspaceRoot, '../rust-boost') },
    ];
    const profiles = options.targets ?? TARGET_PROFILES;
    const baseline = options.baseline !== undefined ? options.baseline : loadBaselineFile(options.baselineFile ?? BASELINE_FILE);
    const rootPackage = options.rootPackage ?? 'vmz-napi';
    const packages = metadata.packages ?? [];
    const workspaceIds = new Set(
        metadata.workspace_members ??
            packages.filter((pkg) => !pkg.source && isUnder(pkg.manifest_path || '', workspaceRoot)).map((pkg) => pkg.id),
    );
    const pkgById = new Map(packages.map((pkg) => [pkg.id, pkg]));
    const workspaceMemberNames = new Set(packages.filter((pkg) => workspaceIds.has(pkg.id)).map((pkg) => pkg.name));
    const context = { workspaceIds, workspaceRoot, internalRoots };

    const errors = [];
    const warnings = [];
    const used = new Set();
    const directDebt = [];

    // 1. Direct declarations of all workspace members.
    for (const pkg of packages) {
        if (!workspaceIds.has(pkg.id)) continue;
        for (const dep of pkg.dependencies ?? []) {
            const declared = { name: dep.name, source: dep.source ?? null, path: dep.path ?? null, kind: dep.kind ?? 'normal', optional: Boolean(dep.optional), target: dep.target ?? null };
            const classification = classifyDependencyDeclaration(declared, context, workspaceMemberNames);
            const label = `${pkg.name} -> ${dep.name}`;
            if (classification.internal) continue;
            if (REMOVED_THIRD_PARTY.includes(dep.name)) {
                errors.push(`${label}: cleared third-party dependency re-added (${classification.source ?? classification.kind})`);
                continue;
            }
            if (classification.kind === 'external-path') {
                errors.push(`${label}: external path dependency outside workspace/internal roots: ${classification.path}`);
                continue;
            }
            if (classification.unpinned) {
                errors.push(`${label}: internal git dependency must use a fixed 40-hex rev: ${classification.source}`);
                continue;
            }
            if (!ALLOWED_THIRD_PARTY.has(dep.name)) {
                errors.push(`${label}: new third-party dependency not in allowlist (${classification.source ?? classification.kind})`);
                continue;
            }
            used.add(dep.name);
            directDebt.push({ member: pkg.name, dependency: dep.name, source: classification.source ?? classification.kind, kind: declared.kind, optional: declared.optional });
        }
    }

    // 2. Resolved graph per shipping target.
    const nodes = new Map((metadata.resolve?.nodes ?? []).map((node) => [node.id, node]));
    const procMacroIds = new Set(
        packages.filter((pkg) => (pkg.targets ?? []).some((target) => target.kind?.includes('proc-macro'))).map((pkg) => pkg.id),
    );
    const workspaceList = [...workspaceIds].filter((id) => pkgById.has(id));
    const productRootIds = workspaceList.filter((id) => pkgById.get(id)?.name === rootPackage);
    const baselinePackages = baseline?.packages ?? null;

    const targetReports = {};
    const reachableByMode = new Map(); // mode -> Map(pkgId -> lineage)
    const reachableAll = new Map(); // pkgId -> { lineage, targets:Set, modes:Set }
    const optionalDeclarations = [];

    for (const pkg of packages) {
        if (!workspaceIds.has(pkg.id)) continue;
        for (const dep of pkg.dependencies ?? []) {
            if (!dep.optional) continue;
            optionalDeclarations.push({ member: pkg.name, dependency: dep.name, source: dep.source ?? 'path', kind: dep.kind ?? 'normal' });
        }
    }

    for (const profile of profiles) {
        const modesByPkg = new Map(); // pkgId -> { modes:Set, lineage:string[] }
        const queue = workspaceList.map((id) => ({ id, mode: 'normal', lineage: [pkgById.get(id)?.name ?? id] }));
        const visited = new Set();
        while (queue.length > 0) {
            const current = queue.shift();
            const key = `${current.id}|${current.mode}`;
            if (visited.has(key)) continue;
            visited.add(key);
            const pkg = pkgById.get(current.id);
            if (!pkg) continue;
            const entry = modesByPkg.get(current.id) ?? { modes: new Set(), lineage: current.lineage };
            entry.modes.add(current.mode);
            modesByPkg.set(current.id, entry);
            const node = nodes.get(current.id);
            if (!node) continue;
            for (const dep of node.deps ?? []) {
                const depPkg = pkgById.get(dep.pkg);
                if (!depPkg) continue;
                const kinds = dep.dep_kinds ?? [{ kind: null, target: null }];
                for (const depKind of kinds) {
                    if (!targetMatches(depKind.target, profile)) continue;
                    const kind = depKind.kind ?? 'normal';
                    if (kind === 'dev' && !workspaceIds.has(current.id)) continue;
                    let nextMode = current.mode;
                    if (kind === 'build') nextMode = 'build';
                    else if (kind === 'dev') nextMode = 'dev';
                    else if (procMacroIds.has(depPkg.id)) nextMode = 'host';
                    queue.push({ id: dep.pkg, mode: nextMode, lineage: [...current.lineage, depPkg.name] });
                }
            }
        }

        const report = { name: profile.name, triple: profile.triple, normal: [], hostMacro: [], build: [], dev: [], optional: [] };
        const seen = { normal: new Set(), hostMacro: new Set(), build: new Set(), dev: new Set() };
        for (const [id, info] of modesByPkg) {
            const pkg = pkgById.get(id);
            if (!pkg) continue;
            const cls = classifyPackage(pkg, context);
            const bucket = info.modes.has('normal') ? 'normal' : info.modes.has('dev') ? 'dev' : info.modes.has('build') ? 'build' : 'hostMacro';
            const label = pkgLabel(pkg, cls);
            if (!seen[bucket].has(label)) {
                seen[bucket].add(label);
                report[bucket].push(label);
            }
            const aggregate = reachableAll.get(id) ?? { lineage: info.lineage, targets: new Set(), modes: new Set(), cls };
            aggregate.targets.add(profile.name);
            for (const mode of info.modes) aggregate.modes.add(mode);
            if (info.lineage.length < aggregate.lineage.length) aggregate.lineage = info.lineage;
            reachableAll.set(id, aggregate);
        }
        for (const bucket of ['normal', 'hostMacro', 'build', 'dev']) report[bucket].sort();
        report.optional = optionalDeclarations
            .filter((entry) => !entry.source || entry.source === 'path' || entry.kind !== 'build')
            .map((entry) => `${entry.member} -> ${entry.dependency}`)
            .sort();
        targetReports[profile.name] = report;
    }

    // 3. Transitive checks across all targets.
    if (nodes.size > 0) {
        for (const [id, info] of reachableAll) {
            const pkg = pkgById.get(id);
            if (!pkg) continue;
            const cls = info.cls;
            if (cls.kind === 'workspace' || cls.kind === 'workspace-path') continue;
            const label = pkgLabel(pkg, cls);
            const chain = info.lineage.join(' -> ');
            if (cls.kind === 'boost-git' || cls.kind === 'binding-git') {
                if (!cls.fixed) {
                    const family = cls.kind === 'boost-git' ? 'Boost' : 'binding';
                    warnings.push(`unpinned transitive ${family} git dependency: ${label} (${cls.source}); expected fixed rev`);
                }
                continue;
            }
            if (cls.kind === 'external-path') {
                errors.push(`transitive external path dependency: ${label} introduced by ${chain} on ${[...info.targets].join(',')}`);
                continue;
            }
            if (cls.kind === 'internal-git' || cls.kind === 'external-git') {
                if (!cls.fixed && cls.kind === 'internal-git') {
                    warnings.push(`unpinned transitive internal git dependency: ${label} (${cls.source}) via ${chain}`);
                }
            }
            if (!baselinePackages) continue;
            const frozen = baselinePackages[pkg.name];
            if (!frozen) {
                errors.push(`new transitive dependency: ${label} introduced by ${chain} on ${[...info.targets].join(',')}`);
                continue;
            }
            const sources = Array.isArray(frozen.sources) ? frozen.sources : [frozen.source];
            if (!sources.includes(cls.source)) {
                errors.push(`dependency source changed: ${label} expected ${sources.join('|')} but got ${cls.source} via ${chain}`);
            }
        }
    }

    let baselineStale = [];
    if (baselinePackages && nodes.size > 0) {
        const present = new Set([...reachableAll.keys()].map((id) => pkgById.get(id)?.name).filter(Boolean));
        baselineStale = Object.keys(baselinePackages).filter((name) => !present.has(name)).sort();
    }

    return {
        ok: errors.length === 0,
        errors,
        warnings,
        used: [...used].sort(),
        directDebt,
        report: { rootPackage, targets: targetReports, optional: optionalDeclarations, staleBaseline: baselineStale },
    };
}

function pkgLabel(pkg, cls) {
    const base = `${pkg.name}@${pkg.version ?? '*'}`;
    if (cls.kind === 'registry') return base;
    if (cls.kind === 'boost-git' || cls.kind === 'binding-git' || cls.kind === 'internal-git' || cls.kind === 'external-git') return `${base} (${cls.repo ?? cls.source})`;
    if (cls.kind === 'external-path') return `${base} (${cls.source})`;
    return base;
}

function classifyDependencyDeclaration(dep, context, workspaceMemberNames) {
    if (!dep.source) {
        if (workspaceMemberNames.has(dep.name)) return { internal: true, kind: 'workspace' };
        if (dep.path) {
            const abs = path.resolve(context.workspaceRoot, dep.path);
            if (isUnder(abs, context.workspaceRoot)) return { internal: true, kind: 'workspace-path' };
            for (const root of context.internalRoots) {
                if (isUnder(abs, root.path)) {
                    if (root.repo === 'boost') return { internal: true, kind: 'internal-path', repo: 'boost' };
                    return { internal: false, kind: 'internal-path', repo: root.repo, source: `path:${abs}`, path: abs };
                }
            }
            return { internal: false, kind: 'external-path', source: `path:${abs}`, path: abs };
        }
        // Source-less dependency that is not a known workspace member and has no path:
        // cargo metadata always emits a path for non-member path deps, so treat as external.
        return { internal: false, kind: 'external-path', source: 'path:unknown', path: '' };
    }
    if (dep.source.startsWith('registry+') || dep.source.startsWith('sparse+')) {
        return { internal: false, kind: 'registry', source: CRATES_IO_SOURCE };
    }
    const git = parseGitSource(dep.source);
    if (git) {
        const repo = INTERNAL_GIT_REPOS[git.url];
        if (repo) {
            if (repo.allowedAsInfrastructure) {
                const kind = repo.id === 'boost' ? 'boost-git' : 'binding-git';
                if (REV_PATTERN.test(git.rev ?? '')) return { internal: true, kind, repo: repo.id };
                return { internal: false, kind, repo: repo.id, source: git.url, unpinned: true };
            }
            return {
                internal: false,
                kind: 'internal-git',
                repo: repo.id,
                source: git.url,
                unpinned: !REV_PATTERN.test(git.rev ?? ''),
            };
        }
        return { internal: false, kind: 'external-git', source: git.url, unpinned: false };
    }
    return { internal: false, kind: 'other', source: dep.source };
}

/** Builds a baseline document from a metadata evaluation result. */
export function buildBaseline(metadata, options = {}) {
    const workspaceRoot = path.resolve(options.workspaceRoot ?? ROOT);
    const internalRoots = options.internalRoots ?? [
        { repo: 'boost', path: path.resolve(workspaceRoot, '../boost.rs') },
        { repo: 'boost', path: path.resolve(workspaceRoot, '../rust-boost') },
    ];
    const profiles = options.targets ?? TARGET_PROFILES;
    const packages = metadata.packages ?? [];
    const workspaceIds = new Set(metadata.workspace_members ?? []);
    const pkgById = new Map(packages.map((pkg) => [pkg.id, pkg]));
    const context = { workspaceIds, workspaceRoot, internalRoots };
    const nodes = new Map((metadata.resolve?.nodes ?? []).map((node) => [node.id, node]));
    const procMacroIds = new Set(
        packages.filter((pkg) => (pkg.targets ?? []).some((target) => target.kind?.includes('proc-macro'))).map((pkg) => pkg.id),
    );
    const workspaceList = [...workspaceIds].filter((id) => pkgById.has(id));

    const entries = new Map();

    for (const profile of profiles) {
        const queue = workspaceList.map((id) => ({ id, mode: 'normal', groups: new Set() }));
        const visited = new Set();
        while (queue.length > 0) {
            const current = queue.shift();
            const key = `${current.id}|${current.mode}|${[...current.groups].sort().join(',')}`;
            if (visited.has(key)) continue;
            visited.add(key);
            const pkg = pkgById.get(current.id);
            if (!pkg) continue;
            const cls = classifyPackage(pkg, context);
            const isVmzInternal = cls.kind === 'workspace' || cls.kind === 'workspace-path';
            const group = !isVmzInternal && current.groups.size === 0 ? entryGroupFor(pkg, cls) : null;
            const groups = isVmzInternal || !group ? current.groups : new Set([...current.groups, group]);
            if (!isVmzInternal && !(cls.repo === 'boost' || cls.kind === 'boost-git' || cls.kind === 'binding-git')) {
                const entry = entries.get(pkg.name) ?? { sources: new Set(), versions: new Set(), owners: new Set() };
                entry.sources.add(cls.source ?? cls.kind);
                entry.versions.add(pkg.version ?? '*');
                for (const g of groups) entry.owners.add(DEBT_OWNER_BY_GROUP[g] ?? DEBT_OWNER_BY_GROUP.other);
                entries.set(pkg.name, entry);
            }
            const node = nodes.get(current.id);
            if (!node) continue;
            for (const dep of node.deps ?? []) {
                const depPkg = pkgById.get(dep.pkg);
                if (!depPkg) continue;
                for (const depKind of dep.dep_kinds ?? [{ kind: null, target: null }]) {
                    if (!targetMatches(depKind.target, profile)) continue;
                    const kind = depKind.kind ?? 'normal';
                    if (kind === 'dev' && !workspaceIds.has(current.id)) continue;
                    let nextMode = current.mode;
                    if (kind === 'build') nextMode = 'build';
                    else if (kind === 'dev') nextMode = 'dev';
                    else if (procMacroIds.has(depPkg.id)) nextMode = 'host';
                    queue.push({ id: dep.pkg, mode: nextMode, groups });
                }
            }
        }
    }

    const out = {};
    for (const name of [...entries.keys()].sort()) {
        const entry = entries.get(name);
        out[name] = {
            sources: [...entry.sources].sort(),
            versions: [...entry.versions].sort(),
            owners: [...entry.owners].sort(),
        };
    }
    return { version: 1, packages: out };
}

function entryGroupFor(pkg, cls) {
    if (cls.repo === 'boost' || cls.kind === 'boost-git') return 'boost';
    if (cls.repo === 'tailwind' || pkg.name === 'tailwind' || pkg.name.startsWith('tailwind')) return 'tailwind';
    if (cls.repo === 'iris' || cls.repo === 'vos' || cls.repo === 'dejavu' || cls.repo === 'oaks') return 'iris';
    if (pkg.name === 'napi' || pkg.name === 'napi-build' || pkg.name === 'napi-derive' || pkg.name.startsWith('napi-') || pkg.name.startsWith('napi_')) return 'napi';
    if (pkg.name === 'serde' || pkg.name === 'serde_json' || pkg.name === 'schemars' || pkg.name.startsWith('serde_')) return 'serde';
    return 'other';
}

export function loadBaselineFile(file) {
    if (!fs.existsSync(file)) return null;
    return JSON.parse(fs.readFileSync(file, 'utf8'));
}

function loadMetadata(root) {
    const run = (args) =>
        spawnSync('cargo', args, {
            cwd: root,
            encoding: 'utf8',
            maxBuffer: 128 * 1024 * 1024,
        });
    let result = run(['metadata', '--locked', '--offline', '--format-version', '1']);
    if (result.error) throw result.error;
    if (result.status !== 0) {
        // A cold CI cache has no offline git checkout yet; fall back to a network resolve.
        result = run(['metadata', '--locked', '--format-version', '1']);
        if (result.error) throw result.error;
    }
    if (result.status !== 0) {
        throw new Error(`cargo metadata failed: ${(result.stderr || '').trim().split('\n').slice(-4).join(' | ')}`);
    }
    return JSON.parse(result.stdout);
}

function summarize(report) {
    const lines = [];
    for (const [name, entry] of Object.entries(report.targets)) {
        lines.push(`  ${name}: normal=${entry.normal.length} hostMacro=${entry.hostMacro.length} build=${entry.build.length} dev=${entry.dev.length}`);
    }
    return lines;
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
    const args = process.argv.slice(2);
    const metadata = loadMetadata(ROOT);
    if (args.includes('--update-baseline')) {
        const baseline = buildBaseline(metadata);
        fs.writeFileSync(BASELINE_FILE, `${JSON.stringify(baseline, null, 2)}\n`);
        console.log(`verify-rust-deps: wrote ${Object.keys(baseline.packages).length} baseline packages to ${path.relative(ROOT, BASELINE_FILE)}`);
        process.exit(0);
    }
    const result = evaluateRustDependencies(metadata);
    const reportIndex = args.indexOf('--report');
    if (reportIndex >= 0 && args[reportIndex + 1]) {
        fs.writeFileSync(args[reportIndex + 1], `${JSON.stringify(result.report, null, 2)}\n`);
    }
    for (const warning of result.warnings) console.warn(`verify-rust-deps warning: ${warning}`);
    if (!result.ok) {
        for (const error of result.errors) console.error(`verify-rust-deps: ${error}`);
        console.error(`verify-rust-deps: ${result.errors.length} violation(s)`);
        process.exit(1);
    }
    const stale = [...ALLOWED_THIRD_PARTY].filter((name) => !result.used.includes(name));
    console.log(`verify-rust-deps: ${result.used.length} allowed third-party direct dependencies`);
    if (stale.length > 0) console.log(`  allowlist entries not currently referenced: ${stale.join(', ')}`);
    for (const line of summarize(result.report)) console.log(line);
    if (result.report.staleBaseline.length > 0) {
        console.log(`  baseline entries no longer reachable (tighten baseline): ${result.report.staleBaseline.join(', ')}`);
    }
}
