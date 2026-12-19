/**
 * Installs dev-server module hooks on every supported Node release.
 *
 * - Node >= 22.15 / 23.5: synchronous `module.registerHooks` shared with the app thread.
 * - Older supported Node (18.19+, 20.6+): asynchronous `module.register` worker running
 *   `legacy-loader.js` with the same policy code.
 *
 * Static named imports from `node:module` are avoided on purpose: old Node fails
 * module instantiation when an export does not exist.
 */

import * as nodeModule from 'node:module';
import { loadSync, resolveSync, type HookState } from './hook-policies.js';

interface NodeModuleCompat {
    registerHooks?: (hooks: {
        resolve?: (specifier: string, context: any, nextResolve: (specifier: string, context: any) => any) => any;
        load?: (url: string, context: any, nextLoad: (url: string, context: any) => any) => any;
    }) => unknown;
    register?: (specifier: string, parentURL?: string, options?: { data?: unknown }) => { unref?: () => void } | undefined;
}

const compat = nodeModule as unknown as NodeModuleCompat;

export type ModuleHookEngine = 'sync' | 'async';

// Node reuses a loader module instance when the same URL is registered twice
// and `initialize` then overwrites the previous state, so each registration gets
// its own URL query.
let registrationCount = 0;

/**
 * Installs the dev-server resolve/load policy for `state`.
 * Throws when the runtime supports neither hook engine.
 */
export function installModuleHooks(state: HookState): ModuleHookEngine {
    if (typeof compat.registerHooks === 'function') {
        compat.registerHooks({
            resolve: (specifier, context, nextResolve) => resolveSync(state, specifier, context, nextResolve),
            load: (url, context, nextLoad) => loadSync(state, url, context, nextLoad),
        });
        return 'sync';
    }
    if (typeof compat.register === 'function') {
        const loaderURL = new URL('./legacy-loader.js', import.meta.url);
        registrationCount += 1;
        loaderURL.searchParams.set('vmz-hook', `${state.kind}-${registrationCount}`);
        const port = compat.register(loaderURL.href, import.meta.url, { data: state });
        port?.unref?.();
        return 'async';
    }
    throw new Error(
        `vmz: dev module hooks require Node >=18.19 (module.register) or >=22.15 (module.registerHooks); found ${process.versions.node}`,
    );
}
