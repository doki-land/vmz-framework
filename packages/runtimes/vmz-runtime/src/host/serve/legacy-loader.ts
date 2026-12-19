/**
 * Asynchronous loader worker for Node releases without `module.registerHooks`.
 *
 * Registered through `module.register()` from `module-hooks.ts`; the resolved
 * policy is the same code the synchronous engine runs (`hook-policies.ts`).
 */

import {
    appParentURL,
    appResolveCandidate,
    decorateDevTokenResult,
    jsonModuleLoad,
    requireResolveURL,
    type HookState,
} from './hook-policies.js';

let state: HookState | null = null;

export function initialize(data: HookState) {
    state = data;
}

export async function resolve(specifier: string, context: any, nextResolve: (specifier: string, context: any) => Promise<any>) {
    if (!state) return nextResolve(specifier, context);
    if (state.kind === 'dev-token') {
        const result = await nextResolve(specifier, context);
        return decorateDevTokenResult(state, specifier, context?.parentURL, result);
    }
    if (!appResolveCandidate(state, specifier, context)) return nextResolve(specifier, context);
    try {
        return await nextResolve(specifier, { ...context, parentURL: appParentURL(state) });
    } catch {
        // Some legacy packages expose only a CommonJS entry.
    }
    const url = requireResolveURL(state, specifier);
    if (url) return { url, shortCircuit: true };
    return nextResolve(specifier, context);
}

export async function load(url: string, context: any, nextLoad: (url: string, context: any) => Promise<any>) {
    if (!state) return nextLoad(url, context);
    if (state.kind !== 'app-resolve') return nextLoad(url, context);
    return jsonModuleLoad(url) ?? nextLoad(url, context);
}
