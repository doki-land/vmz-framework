/**
 * Stage the npm release version into the packages packed for pre-publish
 * verification. `nifty publish --version=X.Y.Z` applies this version during the
 * real publish; the workflow mirrors it before `pnpm pack` so the tarballs under
 * test carry the same manifest and workspace dependency versions.
 *
 * Usage:
 *   node scripts/ci/stage-release-versions.mjs --version=X.Y.Z
 */

import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..');
const VERSION_RE = /^\d+\.\d+\.\d+$/;

const RELEASE_DIRS = [
    'packages/runtimes/vmz',
    'packages/runtimes/vmz-commander',
    'packages/runtimes/vmz-runtime',
    'packages/runtimes/vmz-diagnostic',
    'packages/runtimes/vmz-linux-x64',
    'packages/runtimes/vmz-linux-arm64',
    'packages/runtimes/vmz-win32-x64',
    'packages/runtimes/vmz-win32-arm64',
    'packages/runtimes/vmz-darwin-x64',
    'packages/runtimes/vmz-darwin-arm64',
    'packages/plugins/vmz-plugin',
    'packages/runtimes/vmz-protocol',
];

export function stageReleaseVersions({ root = ROOT, version }) {
    if (!VERSION_RE.test(version)) throw new Error(`invalid release version: ${version}`);
    for (const relative of RELEASE_DIRS) {
        const manifestPath = path.join(root, relative, 'package.json');
        const manifest = JSON.parse(fs.readFileSync(manifestPath, 'utf8'));
        manifest.version = version;
        fs.writeFileSync(manifestPath, `${JSON.stringify(manifest, null, 4)}\n`);
    }
    return RELEASE_DIRS;
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
    const version = process.argv.find((arg) => arg.startsWith('--version='))?.slice('--version='.length);
    if (!version) {
        console.error('usage: node scripts/ci/stage-release-versions.mjs --version=X.Y.Z');
        process.exit(2);
    }
    const staged = stageReleaseVersions({ version });
    console.log(`stage-release-versions: ${staged.length} manifests -> ${version}`);
}