/**
 * Precompiles `vmz.config.ts` and local TS plugin entries into plain ESM.
 *
 * Every supported Node version consumes the same compiled cache output; the host
 * never relies on runtime TypeScript stripping, loaders or global hooks.
 * Type erasure, specifier collection and rewriting all come from Boost/vmz-generator
 * through the N-API binding (`transpileTypeScript`, `collectModuleSpecifiers`,
 * `rewriteModuleSpecifiers`).
 */

import crypto from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { pathToFileURL } from 'node:url';
import { requireNativeAddon, type NativeAddon } from './native-addon.js';

const TS_EXTENSIONS = new Set(['.ts', '.mts']);
const CACHE_FORMAT = 'vmz-config-ts-v1';

type TranspileFn = (source: string, filename: string, sourceMapPath?: string | null) => { code: string; map?: string | null };
type CollectFn = (source: string) => string[];
type RewriteFn = (source: string, rulesJson?: string) => string;
type RewriteImportMetaFn = (source: string, url: string, dirname?: string, filename?: string) => string;

export interface ConfigCompilerNative {
    transpileTypeScript: TranspileFn;
    collectModuleSpecifiers: CollectFn;
    rewriteModuleSpecifiers: RewriteFn;
    rewriteImportMetaUrl: RewriteImportMetaFn;
}

interface PlannedModule {
    abs: string;
    rel: string;
    outRel: string;
    source: string;
    code: string;
    rewrites: Record<string, string>;
}

/** Throws when the loaded native addon lacks the config compilation entry points. */
export function pickConfigCompilerNative(native: NativeAddon = requireNativeAddon()): ConfigCompilerNative {
    const transpile = native.transpileTypeScript;
    const collect = native.collectModuleSpecifiers;
    const rewrite = native.rewriteModuleSpecifiers;
    const rewriteImportMeta = native.rewriteImportMeta;
    if (
        typeof transpile !== 'function' ||
        typeof collect !== 'function' ||
        typeof rewrite !== 'function' ||
        typeof rewriteImportMeta !== 'function'
    ) {
        throw new Error(
            'vmz: native addon is missing the TypeScript config compiler entry points (transpileTypeScript/collectModuleSpecifiers/rewriteModuleSpecifiers/rewriteImportMeta); rebuild the native addon',
        );
    }
    return {
        transpileTypeScript: transpile as TranspileFn,
        collectModuleSpecifiers: collect as CollectFn,
        rewriteModuleSpecifiers: rewrite as RewriteFn,
        rewriteImportMeta: rewriteImportMeta as RewriteImportMetaFn,
    };
}

function compiledOutRel(project: string, abs: string): string {
    const rel = path.relative(project, abs);
    if (rel.startsWith('..') || path.isAbsolute(rel)) {
        throw new Error(`vmz: config module resolves outside the project root: ${abs}`);
    }
    const ext = path.extname(rel).toLowerCase();
    if (ext === '.tsx') {
        throw new Error(`vmz: TSX modules are not supported in vmz.config graph: ${rel}`);
    }
    if (!TS_EXTENSIONS.has(ext)) {
        throw new Error(`vmz: unexpected config module extension '${ext}' for ${rel}`);
    }
    // Always forward slashes so keys, logs and emitted paths are platform-neutral.
    return `${rel.slice(0, -ext.length)}.mjs`.split(path.sep).join('/');
}

function fileExists(p: string): boolean {
    try {
        return fs.statSync(p).isFile();
    } catch {
        return false;
    }
}

type ResolvedTarget = { target: string; kind: 'ts' | 'js' | 'missing' };

function resolveRelativeTarget(fromFile: string, specifier: string): ResolvedTarget {
    const base = path.resolve(path.dirname(fromFile), specifier);
    const ext = path.extname(base).toLowerCase();
    if (ext === '.tsx') return { target: base, kind: 'missing' };
    if (TS_EXTENSIONS.has(ext)) {
        return fileExists(base) ? { target: base, kind: 'ts' } : { target: base, kind: 'missing' };
    }
    if (ext === '.js' || ext === '.mjs' || ext === '.cjs') {
        if (fileExists(base)) return { target: base, kind: 'js' };
        // TypeScript-style import of a compiled extension pointing at the TS source.
        const tsGuess = ext === '.mjs' ? `${base.slice(0, -4)}.mts` : `${base.slice(0, -3)}.ts`;
        if (fileExists(tsGuess)) return { target: tsGuess, kind: 'ts' };
        return { target: base, kind: 'missing' };
    }
    if (ext === '') {
        for (const suffix of ['.ts', '.mts']) {
            if (fileExists(base + suffix)) return { target: base + suffix, kind: 'ts' };
        }
        for (const suffix of ['.js', '.mjs']) {
            if (fileExists(base + suffix)) return { target: base + suffix, kind: 'js' };
        }
    }
    return { target: base, kind: 'missing' };
}

/** Output specifier that points at the mirrored `.mjs` file of a compiled TS target. */
function compiledSpecifier(specifier: string): string {
    if (/\.(ts|mts)$/i.test(specifier)) return specifier.replace(/\.(ts|mts)$/i, '.mjs');
    if (/\.(js|mjs)$/i.test(specifier)) return specifier.replace(/\.(js|mjs)$/i, '.mjs');
    return `${specifier}.mjs`;
}

export function computeGraphKey(modules: PlannedModule[]): string {
    const hash = crypto.createHash('sha256');
    hash.update(`${CACHE_FORMAT}\0`);
    const ordered = [...modules].sort((a, b) => a.outRel.localeCompare(b.outRel));
    for (const mod of ordered) {
        const sourceHash = crypto.createHash('sha256').update(mod.source, 'utf8').digest('hex');
        hash.update(mod.rel);
        hash.update('\0');
        hash.update(sourceHash);
        hash.update('\0');
        hash.update(JSON.stringify(mod.rewrites));
        hash.update('\n');
    }
    return hash.digest('hex');
}

/** Directory that holds compiled config graphs inside the project cache. */
export function configCacheRoot(project: string): string {
    return path.join(project, 'node_modules', '.cache', 'vmz-config');
}

function planGraph(project: string, entryAbs: string, native: ConfigCompilerNative): PlannedModule[] {
    const planned: PlannedModule[] = [];
    const byAbs = new Map<string, PlannedModule>();
    const queue: string[] = [entryAbs];
    while (queue.length > 0) {
        const abs = queue.shift() as string;
        if (byAbs.has(abs)) continue;
        const rel = path.relative(project, abs).split(path.sep).join('/');
        const outRel = compiledOutRel(project, abs);
        const source = fs.readFileSync(abs, 'utf8');
        let result: { code: string; map?: string | null };
        try {
            result = native.transpileTypeScript(source, rel);
        } catch (err) {
            throw new Error(`vmz: failed to compile ${rel}: ${err instanceof Error ? err.message : String(err)}`);
        }
        const code = String(result?.code ?? '');
        // Adjacent-resource reads (`new URL('./x.json', import.meta.url)`) must
        // still point at the author's source file, not the cache directory.
        let sourcePinned: string;
        try {
            sourcePinned = native.rewriteImportMeta(code, pathToFileURL(abs).href, path.dirname(abs), abs);
        } catch (err) {
            throw new Error(`vmz: failed to pin import.meta fields in ${rel}: ${err instanceof Error ? err.message : String(err)}`);
        }
        let specifiers: string[];
        try {
            specifiers = native.collectModuleSpecifiers(sourcePinned);
        } catch (err) {
            throw new Error(`vmz: failed to collect imports from ${rel}: ${err instanceof Error ? err.message : String(err)}`);
        }
        const rewrites: Record<string, string> = {};
        for (const specifier of specifiers) {
            if (!specifier.startsWith('./') && !specifier.startsWith('../')) continue;
            const resolved = resolveRelativeTarget(abs, specifier);
            if (resolved.kind === 'missing') {
                throw new Error(`vmz: cannot resolve '${specifier}' imported from ${rel}`);
            }
            if (resolved.kind === 'js') continue;
            // TS target: mirror into the same relative layout as compiled `.mjs`.
            compiledOutRel(project, resolved.target);
            rewrites[specifier] = compiledSpecifier(specifier);
            if (!byAbs.has(resolved.target)) queue.push(resolved.target);
        }
        let rewritten = sourcePinned;
        if (Object.keys(rewrites).length > 0) {
            try {
                rewritten = native.rewriteModuleSpecifiers(sourcePinned, JSON.stringify({ exact: rewrites, tsExtToJs: false }));
            } catch (err) {
                throw new Error(`vmz: failed to rewrite imports in ${rel}: ${err instanceof Error ? err.message : String(err)}`);
            }
        }
        const module: PlannedModule = { abs, rel, outRel, source, code: rewritten, rewrites };
        byAbs.set(abs, module);
        planned.push(module);
    }
    return planned;
}

function materialize(cacheRoot: string, key: string, modules: PlannedModule[]): string {
    const finalDir = path.join(cacheRoot, key);
    if (fs.existsSync(finalDir)) return finalDir;
    fs.mkdirSync(cacheRoot, { recursive: true });
    const tmpDir = path.join(cacheRoot, `tmp-${process.pid}-${crypto.randomBytes(6).toString('hex')}`);
    fs.mkdirSync(tmpDir, { recursive: true });
    try {
        for (const mod of modules) {
            const target = path.join(tmpDir, ...mod.outRel.split('/'));
            fs.mkdirSync(path.dirname(target), { recursive: true });
            fs.writeFileSync(target, mod.code, 'utf8');
        }
        fs.renameSync(tmpDir, finalDir);
    } catch (err) {
        try {
            fs.rmSync(tmpDir, { recursive: true, force: true });
        } catch {
            /* ignore cleanup failure */
        }
        if (fs.existsSync(finalDir)) return finalDir;
        throw err;
    }
    return finalDir;
}

/**
 * Compiles the TS module graph rooted at `entryAbs` and returns the file URL of
 * the compiled entry module (mirrored layout under the project cache).
 */
export function prepareHostModuleHref(project: string, entryAbs: string, native?: ConfigCompilerNative): string {
    const projectRoot = path.resolve(project);
    const abs = path.resolve(entryAbs);
    const ext = path.extname(abs).toLowerCase();
    if (!TS_EXTENSIONS.has(ext)) return pathToFileURL(abs).href;
    const compiler = native ?? pickConfigCompilerNative();
    const modules = planGraph(projectRoot, abs, compiler);
    const key = computeGraphKey(modules);
    const dir = materialize(configCacheRoot(projectRoot), key, modules);
    const entry = modules.find((mod) => mod.abs === abs);
    if (!entry) throw new Error(`vmz: config entry missing from compiled graph: ${abs}`);
    return pathToFileURL(path.join(dir, entry.outRel)).href;
}

/** Exposed for tests: plan a graph without writing it. */
export function planConfigGraph(project: string, entryAbs: string, native: ConfigCompilerNative): PlannedModule[] {
    return planGraph(path.resolve(project), path.resolve(entryAbs), native);
}
