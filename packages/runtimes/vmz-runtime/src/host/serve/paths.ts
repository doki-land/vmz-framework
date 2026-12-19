import { existsSync } from 'node:fs';
import { createRequire } from 'node:module';
import path from 'node:path';
import { createAppResolveState } from './hook-policies.js';
import { installModuleHooks } from './module-hooks.js';
import { serveState } from './state.js';

const require = createRequire(import.meta.url);

export function projectRootForResolve() {
    const fromEnv = typeof process.env.VMZ_PROJECT_ROOT === 'string' ? process.env.VMZ_PROJECT_ROOT.trim() : '';
    if (fromEnv) return path.resolve(fromEnv);
    return process.cwd();
}

export function appPackageRequireResolve() {
    if (!serveState.appPackageRequire) {
        const root = projectRootForResolve();
        const pkg = path.join(root, 'package.json');
        serveState.appPackageRequire = existsSync(pkg) ? createRequire(pkg) : require;
    }
    return serveState.appPackageRequire;
}

export function installAppModuleResolveHooks() {
    installModuleHooks(createAppResolveState(projectRootForResolve(), serveState.distDir));
}
