/**
 * Shared project path resolution for the Node CLI host .
 */

import { existsSync, readFileSync } from 'node:fs';
import path from 'node:path';

export interface ResolveWorkspaceDirsOpts {
    cwd?: string;
    path?: string;
    outDir?: string;
}

export interface PackageMeta {
    name?: string;
    private?: boolean;
}

export function findPackageJson(startDir: string): string | null {
    let dir = path.resolve(startDir);
    for (;;) {
        const candidate = path.join(dir, 'package.json');
        if (existsSync(candidate)) return candidate;
        const parent = path.dirname(dir);
        if (parent === dir) return null;
        dir = parent;
    }
}

const CONFIG_FILE_NAMES = [
    'vmz.config.ts',
    'vmz.config.mts',
    'vmz.config.js',
    'vmz.config.mjs',
    'vmz.config.cjs',
];

/**
 * Find the project root that owns a `vmz format` target. Stop at the nearest
 * project boundary instead of climbing out of the project into unrelated
 * ancestor files (for example a stray `package.json` in the user's home dir).
 * @param {string} startDir
 */
export function findFormatConfigRoot(startDir: string): string {
    const start = path.resolve(startDir);
    let dir = start;
    for (;;) {
        if (CONFIG_FILE_NAMES.some((name) => existsSync(path.join(dir, name)))) return dir;
        if (
            existsSync(path.join(dir, 'package.json')) ||
            existsSync(path.join(dir, 'Cargo.toml')) ||
            existsSync(path.join(dir, '.git'))
        ) {
            return dir;
        }
        const parent = path.dirname(dir);
        if (parent === dir) return start;
        dir = parent;
    }
}

/** Resolve project root + out dir from CLI args / cwd. Prefers an explicit path; otherwise walks up for package.json with `src/`. */
export function resolveWorkspaceDirs(opts: ResolveWorkspaceDirsOpts = {}): {
    project: string;
    outDir: string;
    cwd: string;
} {
    const cwd = opts.cwd ?? process.cwd();
    const input = path.resolve(cwd, opts.path ?? '.');

    let project = input;
    if (!existsSync(path.join(project, 'src')) && !existsSync(path.join(project, 'package.json'))) {
        const pkg = findPackageJson(cwd);
        if (pkg) project = path.dirname(pkg);
    }

    const outDir = opts.outDir ? (path.isAbsolute(opts.outDir) ? opts.outDir : path.join(project, opts.outDir)) : path.join(project, 'dist');

    return { project, outDir, cwd };
}

export function readPackageMeta(projectRoot: string): PackageMeta | null {
    const pkgPath = path.join(projectRoot, 'package.json');
    if (!existsSync(pkgPath)) return null;
    try {
        return JSON.parse(readFileSync(pkgPath, 'utf8'));
    } catch {
        return null;
    }
}
