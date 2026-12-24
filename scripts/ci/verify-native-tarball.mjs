/**
 * Release tarball verification for the native platform packages and the main
 * `@vmz/vmz` package.
 *
 * The ABI gate proves the built `.node` files are loadable; this gate proves
 * the tarballs that user installs actually contain those exact bytes and the
 * manifests that make npm pick the right platform package.
 *
 * Usage:
 *   node scripts/ci/verify-native-tarball.mjs --tarballs dist/tarballs --native-dir dist/native-flat --version X.Y.Z
 */

import { createHash } from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { gunzipSync } from 'node:zlib';

import { VMZ_NODE_RANGE } from '../../packages/runtimes/vmz/bin/node-policy.mjs';

/** Shipping native packages and the manifest facts npm uses to select them. */
export const PLATFORM_PACKAGES = [
    { short: 'linux-x64', name: '@vmz/vmz-linux-x64', os: ['linux'], cpu: ['x64'], nodeFile: 'vmz.linux-x64-gnu.node' },
    { short: 'linux-arm64', name: '@vmz/vmz-linux-arm64', os: ['linux'], cpu: ['arm64'], nodeFile: 'vmz.linux-arm64-gnu.node' },
    { short: 'win32-x64', name: '@vmz/vmz-win32-x64', os: ['win32'], cpu: ['x64'], nodeFile: 'vmz.win32-x64-msvc.node' },
    { short: 'win32-arm64', name: '@vmz/vmz-win32-arm64', os: ['win32'], cpu: ['arm64'], nodeFile: 'vmz.win32-arm64-msvc.node' },
    { short: 'darwin-x64', name: '@vmz/vmz-darwin-x64', os: ['darwin'], cpu: ['x64'], nodeFile: 'vmz.darwin-x64.node' },
    { short: 'darwin-arm64', name: '@vmz/vmz-darwin-arm64', os: ['darwin'], cpu: ['arm64'], nodeFile: 'vmz.darwin-arm64.node' },
];

export const MAIN_PACKAGE_NAME = '@vmz/vmz';

function readString(buffer, offset, length) {
    const slice = buffer.subarray(offset, offset + length);
    const zero = slice.indexOf(0);
    return slice.subarray(0, zero === -1 ? slice.length : zero).toString('utf8');
}

function readOctal(buffer, offset, length) {
    const text = readString(buffer, offset, length).trim();
    if (!text) return 0;
    return Number.parseInt(text, 8);
}

/**
 * Reads a gzipped tar archive into a map of normalized entry path -> content.
 * Only regular files are returned; directories, pax headers and links are skipped.
 */
export function readTarballEntries(buffer) {
    const raw = gunzipSync(buffer);
    const entries = new Map();
    let offset = 0;
    let pendingName = null;
    while (offset + 512 <= raw.length) {
        const header = raw.subarray(offset, offset + 512);
        if (header.every((byte) => byte === 0)) break;
        const name = readString(header, 0, 100);
        const size = readOctal(header, 124, 12);
        const type = String.fromCharCode(header[156] || 0x30);
        const prefix = readString(header, 345, 155);
        const dataStart = offset + 512;
        const content = raw.subarray(dataStart, dataStart + size);
        offset = dataStart + Math.ceil(size / 512) * 512;
        if (type === 'L') {
            pendingName = content.toString('utf8').replace(/\0+$/, '');
            continue;
        }
        if (type === 'x' || type === 'g') continue;
        const full = pendingName ?? (prefix ? `${prefix}/${name}` : name);
        pendingName = null;
        if (type !== '0' && type !== '\0') continue;
        const normalized = full.replace(/^\.\//, '').replace(/^package\//, '');
        entries.set(normalized, Buffer.from(content));
    }
    return entries;
}

export function sha256Hex(buffer) {
    return createHash('sha256').update(buffer).digest('hex');
}

function readJsonEntry(entries, name) {
    const buffer = entries.get(name);
    if (!buffer) return { error: `missing ${name}` };
    try {
        return { value: JSON.parse(buffer.toString('utf8')) };
    } catch (error) {
        return { error: `${name} is not valid JSON: ${error.message}` };
    }
}

function sameStringSet(actual, expected) {
    if (!Array.isArray(actual)) return false;
    const left = [...actual].sort();
    const right = [...expected].sort();
    return left.length === right.length && left.every((value, index) => value === right[index]);
}

/** Verifies one native platform tarball against the staged `.node` artifact. */
export function evaluatePlatformTarball({ platform, entries, sourceNode, expectedVersion }) {
    const errors = [];
    const manifestResult = readJsonEntry(entries, 'package.json');
    if (manifestResult.error) {
        errors.push(`${platform.name}: ${manifestResult.error}`);
    } else {
        const manifest = manifestResult.value;
        if (manifest.name !== platform.name) errors.push(`${platform.name}: manifest name is ${manifest.name}`);
        if (manifest.version !== expectedVersion) errors.push(`${platform.name}: manifest version is ${manifest.version}, expected ${expectedVersion}`);
        if (!sameStringSet(manifest.os, platform.os)) errors.push(`${platform.name}: os is ${JSON.stringify(manifest.os)}, expected ${JSON.stringify(platform.os)}`);
        if (!sameStringSet(manifest.cpu, platform.cpu)) errors.push(`${platform.name}: cpu is ${JSON.stringify(manifest.cpu)}, expected ${JSON.stringify(platform.cpu)}`);
        if (manifest.main !== platform.nodeFile) errors.push(`${platform.name}: main is ${manifest.main}, expected ${platform.nodeFile}`);
        if (!Array.isArray(manifest.files) || !manifest.files.includes(platform.nodeFile)) {
            errors.push(`${platform.name}: files does not include ${platform.nodeFile}`);
        }
    }
    const nodeEntry = entries.get(platform.nodeFile);
    if (!nodeEntry) {
        errors.push(`${platform.name}: tarball does not contain ${platform.nodeFile}`);
    } else if (sourceNode) {
        const want = sha256Hex(sourceNode);
        const got = sha256Hex(nodeEntry);
        if (got !== want) errors.push(`${platform.name}: ${platform.nodeFile} sha256 ${got} != staged ${want}`);
    }
    const extraNodes = [...entries.keys()].filter((name) => name.endsWith('.node') && name !== platform.nodeFile);
    if (extraNodes.length > 0) errors.push(`${platform.name}: unexpected native addons in tarball: ${extraNodes.join(', ')}`);
    return { ok: errors.length === 0, errors };
}

/** Verifies the main `@vmz/vmz` tarball pins every platform package to this release. */
export function evaluateMainTarball({ entries, expectedVersion, expectedNodeRange = VMZ_NODE_RANGE }) {
    const errors = [];
    const manifestResult = readJsonEntry(entries, 'package.json');
    if (manifestResult.error) {
        return { ok: false, errors: [`${MAIN_PACKAGE_NAME}: ${manifestResult.error}`] };
    }
    const manifest = manifestResult.value;
    const publishedName = manifest.publishConfig?.name ?? manifest.name;
    if (publishedName !== MAIN_PACKAGE_NAME) errors.push(`${MAIN_PACKAGE_NAME}: manifest name is ${publishedName}`);
    if (manifest.version !== expectedVersion) errors.push(`${MAIN_PACKAGE_NAME}: manifest version is ${manifest.version}, expected ${expectedVersion}`);
    if (manifest.engines?.node !== expectedNodeRange) {
        errors.push(`${MAIN_PACKAGE_NAME}: engines.node is '${manifest.engines?.node ?? '<missing>'}', expected '${expectedNodeRange}'`);
    }
    const optional = manifest.optionalDependencies ?? {};
    for (const platform of PLATFORM_PACKAGES) {
        const pinned = optional[platform.name];
        if (pinned !== expectedVersion) {
            errors.push(`${MAIN_PACKAGE_NAME}: optionalDependencies['${platform.name}'] is '${pinned ?? '<missing>'}', expected '${expectedVersion}'`);
        }
    }
    const bundledNodes = [...entries.keys()].filter((name) => name.endsWith('.node'));
    if (bundledNodes.length > 0) {
        errors.push(`${MAIN_PACKAGE_NAME}: main tarball must not bundle native addons: ${bundledNodes.join(', ')}`);
    }
    return { ok: errors.length === 0, errors };
}

/** Collects tarball files from the expected naming layout used by the publish workflow. */
export function evaluateTarballDirectory({ tarballDir, nativeDir, version, nodeRange = VMZ_NODE_RANGE }) {
    const errors = [];
    for (const platform of PLATFORM_PACKAGES) {
        const tarballPath = path.join(tarballDir, `${platform.short}.tgz`);
        if (!fs.existsSync(tarballPath)) {
            errors.push(`missing platform tarball ${platform.short}.tgz`);
            continue;
        }
        const entries = readTarballEntries(fs.readFileSync(tarballPath));
        const sourceNodePath = nativeDir ? path.join(nativeDir, platform.short, platform.nodeFile) : null;
        if (nativeDir && !fs.existsSync(sourceNodePath)) {
            errors.push(`${platform.name}: staged artifact ${platform.short}/${platform.nodeFile} is missing`);
            continue;
        }
        const sourceNode = sourceNodePath ? fs.readFileSync(sourceNodePath) : null;
        errors.push(...evaluatePlatformTarball({ platform, entries, sourceNode, expectedVersion: version }).errors);
    }
    const mainPath = path.join(tarballDir, 'vmz.tgz');
    if (!fs.existsSync(mainPath)) {
        errors.push('missing main tarball vmz.tgz');
    } else {
        const entries = readTarballEntries(fs.readFileSync(mainPath));
        errors.push(...evaluateMainTarball({ entries, expectedVersion: version, expectedNodeRange: nodeRange }).errors);
    }
    return { ok: errors.length === 0, errors };
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
    const args = process.argv.slice(2);
    const option = (name) => {
        const inline = args.find((arg) => arg.startsWith(`${name}=`));
        if (inline) return inline.slice(name.length + 1);
        const index = args.indexOf(name);
        return index >= 0 ? args[index + 1] : undefined;
    };
    const tarballDir = option('--tarballs');
    const nativeDir = option('--native-dir');
    const version = option('--version');
    if (!tarballDir || !version) {
        console.error('usage: node scripts/ci/verify-native-tarball.mjs --tarballs <dir> --version X.Y.Z [--native-dir <dir>]');
        process.exit(2);
    }
    const result = evaluateTarballDirectory({ tarballDir: path.resolve(tarballDir), nativeDir: nativeDir ? path.resolve(nativeDir) : null, version });
    if (!result.ok) {
        for (const error of result.errors) console.error(`verify-native-tarball: ${error}`);
        process.exit(1);
    }
    console.log(`verify-native-tarball: ${PLATFORM_PACKAGES.length} platform tarballs and ${MAIN_PACKAGE_NAME} match ${version}`);
}
