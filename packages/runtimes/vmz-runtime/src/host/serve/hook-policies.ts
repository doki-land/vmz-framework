/**
 * Resolve/load policies shared by both hook engines of the dev server:
 * - synchronous `module.registerHooks` (Node >= 22.15 / 23.5),
 * - asynchronous `module.register` loader worker (older supported Node releases).
 *
 * The policy code lives here once so the two engines cannot drift apart.
 */

import { existsSync, readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import path from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

type RequireFn = ReturnType<typeof createRequire>;

/** State for redirecting bare package imports of compiled app modules to the project root. */
export interface AppResolveState {
    kind: 'app-resolve';
    projectRoot: string;
    distDir: string;
    appRequire?: RequireFn | null;
}

/** State for appending the HMR generation token to relative imports under the dist tree. */
export interface DevTokenState {
    kind: 'dev-token';
    distDir: string;
    distUrlPrefix: string;
}

export type HookState = AppResolveState | DevTokenState;

export function createAppResolveState(projectRoot: string, distDir: string): AppResolveState {
    return { kind: 'app-resolve', projectRoot, distDir, appRequire: null };
}

export function createDevTokenState(distDir: string): DevTokenState {
    const prefix = pathToFileURL(distDir.endsWith(path.sep) ? distDir : `${distDir}${path.sep}`).href;
    return { kind: 'dev-token', distDir, distUrlPrefix: prefix };
}

function appRequireFor(state: AppResolveState): RequireFn {
    if (!state.appRequire) {
        const pkg = path.join(state.projectRoot, 'package.json');
        state.appRequire = existsSync(pkg) ? createRequire(pkg) : createRequire(import.meta.url);
    }
    return state.appRequire;
}

/** Bare specifier imported from a compiled app module under `distDir`? */
export function appResolveCandidate(state: AppResolveState, specifier: string, context: any): boolean {
    if (!specifier) return false;
    if (
        specifier.startsWith('.') ||
        specifier.startsWith('node:') ||
        specifier.startsWith('file:') ||
        specifier.startsWith('#')
    ) {
        return false;
    }
    if (context?.parentURL?.startsWith('file:')) {
        try {
            const parentPath = fileURLToPath(context.parentURL);
            return parentPath.startsWith(state.distDir + path.sep);
        } catch {
            return false;
        }
    }
    return true;
}

export function appParentURL(state: AppResolveState): string {
    return pathToFileURL(path.join(state.projectRoot, 'package.json')).href;
}

export function requireResolveURL(state: AppResolveState, specifier: string): string | null {
    try {
        return pathToFileURL(appRequireFor(state).resolve(specifier)).href;
    } catch {
        return null;
    }
}

/**
 * Rewrites a resolved dev import to carry the parent's `t` generation token.
 * Shared by both engines; `result` must already be resolved.
 */
export function decorateDevTokenResult(state: DevTokenState, specifier: string, parentURL: string | undefined, result: any) {
    if (!specifier.startsWith('.') || !parentURL || !result?.url) return result;
    let token = '';
    try {
        token = new URL(parentURL).searchParams.get('t') || '';
    } catch {
        return result;
    }
    if (!token) return result;
    if (!result.url.startsWith('file:')) return result;
    if (!result.url.startsWith(state.distUrlPrefix)) {
        try {
            if (!fileURLToPath(result.url).startsWith(state.distDir)) return result;
        } catch {
            return result;
        }
    }
    const u = new URL(result.url);
    if (u.searchParams.get('t') === token) return result;
    u.searchParams.set('t', token);
    return { ...result, url: u.href, shortCircuit: true };
}

/** JSON file → ESM default export (`source` string), shared by both engines. */
export function jsonModuleLoad(url: string): { format: string; shortCircuit: boolean; source: string } | null {
    const pathOnly = url.split('?')[0].split('#')[0];
    if (!pathOnly.endsWith('.json')) return null;
    try {
        const filePath = fileURLToPath(pathOnly);
        const raw = readFileSync(filePath, 'utf8');
        return { format: 'module', shortCircuit: true, source: `export default ${raw}` };
    } catch {
        return null;
    }
}

/** Synchronous resolve policy used by `module.registerHooks`. */
export function resolveSync(state: HookState, specifier: string, context: any, nextResolve: (specifier: string, context: any) => any) {
    if (state.kind === 'dev-token') {
        const result = nextResolve(specifier, context);
        return decorateDevTokenResult(state, specifier, context?.parentURL, result);
    }
    if (!appResolveCandidate(state, specifier, context)) return nextResolve(specifier, context);
    try {
        return nextResolve(specifier, { ...context, parentURL: appParentURL(state) });
    } catch {
        // Some legacy packages expose only a CommonJS entry.
    }
    const url = requireResolveURL(state, specifier);
    if (url) return { url, shortCircuit: true };
    return nextResolve(specifier, context);
}

/** Synchronous load policy used by `module.registerHooks`. */
export function loadSync(state: HookState, url: string, context: any, nextLoad: (url: string, context: any) => any) {
    if (state.kind !== 'app-resolve') return nextLoad(url, context);
    return jsonModuleLoad(url) ?? nextLoad(url, context);
}
