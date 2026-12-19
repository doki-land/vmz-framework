/**
 * Fixtures for the release tarball verification gate.
 */

import assert from 'node:assert/strict';
import { test } from 'node:test';
import { gzipSync } from 'node:zlib';

import {
    evaluateMainTarball,
    evaluatePlatformTarball,
    PLATFORM_PACKAGES,
    readTarballEntries,
} from './verify-native-tarball.mjs';

function tarHeader(name, size) {
    const header = Buffer.alloc(512);
    header.write(name, 0, 100, 'utf8');
    header.write('0000644\0', 100, 8, 'ascii');
    header.write('0000000\0', 108, 8, 'ascii');
    header.write('0000000\0', 116, 8, 'ascii');
    header.write(`${size.toString(8).padStart(11, '0')}\0`, 124, 12, 'ascii');
    header.write('00000000000\0', 136, 12, 'ascii');
    header.fill(0x20, 148, 156);
    header.write('0', 156, 1, 'ascii');
    header.write('ustar\0', 257, 6, 'ascii');
    header.write('00', 263, 2, 'ascii');
    let checksum = 0;
    for (const byte of header) checksum += byte;
    header.write(`${checksum.toString(8).padStart(6, '0')}\0 `, 148, 8, 'ascii');
    return header;
}

function buildTgz(files) {
    const chunks = [];
    for (const [name, content] of Object.entries(files)) {
        const data = Buffer.isBuffer(content) ? content : Buffer.from(content, 'utf8');
        chunks.push(tarHeader(`package/${name}`, data.length));
        chunks.push(data);
        const padding = (512 - (data.length % 512)) % 512;
        if (padding) chunks.push(Buffer.alloc(padding));
    }
    chunks.push(Buffer.alloc(1024));
    return gzipSync(Buffer.concat(chunks));
}

const PLATFORM = PLATFORM_PACKAGES.find((entry) => entry.short === 'linux-x64');
const NODE_BYTES = Buffer.from('fake-native-addon-bytes');

function platformManifest(overrides = {}) {
    return JSON.stringify({
        name: PLATFORM.name,
        version: '1.2.3',
        os: PLATFORM.os,
        cpu: PLATFORM.cpu,
        main: PLATFORM.nodeFile,
        files: [PLATFORM.nodeFile, 'README.md'],
        ...overrides,
    });
}

test('a matching platform tarball passes and exposes the staged bytes', () => {
    const entries = readTarballEntries(
        buildTgz({
            'package.json': platformManifest(),
            [PLATFORM.nodeFile]: NODE_BYTES,
            'README.md': '# readme',
        }),
    );
    const result = evaluatePlatformTarball({
        platform: PLATFORM,
        entries,
        sourceNode: Buffer.from(NODE_BYTES),
        expectedVersion: '1.2.3',
    });
    assert.equal(result.ok, true, result.errors.join('\n'));
});

test('a platform tarball with different native bytes is rejected', () => {
    const entries = readTarballEntries(
        buildTgz({
            'package.json': platformManifest(),
            [PLATFORM.nodeFile]: Buffer.from('other-bytes'),
        }),
    );
    const result = evaluatePlatformTarball({
        platform: PLATFORM,
        entries,
        sourceNode: NODE_BYTES,
        expectedVersion: '1.2.3',
    });
    assert.equal(result.ok, false);
    assert.match(result.errors.join('\n'), /sha256 .* != staged/);
});

test('platform manifest must select the right os, cpu and main', () => {
    const entries = readTarballEntries(
        buildTgz({
            'package.json': platformManifest({ os: ['win32'], cpu: ['arm64'], main: 'vmz.other.node' }),
            [PLATFORM.nodeFile]: NODE_BYTES,
        }),
    );
    const result = evaluatePlatformTarball({
        platform: PLATFORM,
        entries,
        sourceNode: NODE_BYTES,
        expectedVersion: '1.2.3',
    });
    assert.equal(result.ok, false);
    const text = result.errors.join('\n');
    assert.match(text, /os is \["win32"\]/);
    assert.match(text, /cpu is \["arm64"\]/);
    assert.match(text, /main is vmz\.other\.node/);
});

test('platform tarball version and native file presence are enforced', () => {
    const entries = readTarballEntries(
        buildTgz({
            'package.json': platformManifest({ version: '1.2.2' }),
            'README.md': '# readme',
        }),
    );
    const result = evaluatePlatformTarball({
        platform: PLATFORM,
        entries,
        sourceNode: NODE_BYTES,
        expectedVersion: '1.2.3',
    });
    assert.equal(result.ok, false);
    const text = result.errors.join('\n');
    assert.match(text, /manifest version is 1\.2\.2, expected 1\.2\.3/);
    assert.match(text, /does not contain vmz\.linux-x64-gnu\.node/);
});

test('main tarball must pin every platform package and keep the node range', () => {
    const manifest = {
        name: '@vmz/vmz',
        version: '1.2.3',
        engines: { node: '^18.20.8 || ^20.19.0 || ^22.14.0 || >=24.12.0' },
        optionalDependencies: Object.fromEntries(PLATFORM_PACKAGES.map((entry) => [entry.name, '1.2.3'])),
    };
    const entries = readTarballEntries(buildTgz({ 'package.json': JSON.stringify(manifest), 'dist/index.js': 'export {}' }));
    const result = evaluateMainTarball({ entries, expectedVersion: '1.2.3' });
    assert.equal(result.ok, true, result.errors.join('\n'));
});

test('main tarball accepts the workspace name when publishConfig.name is the registry name', () => {
    const manifest = {
        name: 'vmz',
        publishConfig: { access: 'public', name: '@vmz/vmz' },
        version: '1.2.3',
        engines: { node: '^18.20.8 || ^20.19.0 || ^22.14.0 || >=24.12.0' },
        optionalDependencies: Object.fromEntries(PLATFORM_PACKAGES.map((entry) => [entry.name, '1.2.3'])),
    };
    const entries = readTarballEntries(buildTgz({ 'package.json': JSON.stringify(manifest), 'dist/index.js': 'export {}' }));
    const result = evaluateMainTarball({ entries, expectedVersion: '1.2.3' });
    assert.equal(result.ok, true, result.errors.join('\n'));
});

test('main tarball rejects workspace protocol pins, bundled addons and old node floor', () => {
    const manifest = {
        name: '@vmz/vmz',
        version: '1.2.3',
        engines: { node: '>=24.12.0' },
        optionalDependencies: {
            ...Object.fromEntries(PLATFORM_PACKAGES.slice(1).map((entry) => [entry.name, '1.2.3'])),
            '@vmz/vmz-linux-x64': 'workspace:*',
        },
    };
    const entries = readTarballEntries(
        buildTgz({
            'package.json': JSON.stringify(manifest),
            'vmz.linux-x64-gnu.node': NODE_BYTES,
        }),
    );
    const result = evaluateMainTarball({ entries, expectedVersion: '1.2.3' });
    assert.equal(result.ok, false);
    const text = result.errors.join('\n');
    assert.match(text, /optionalDependencies\['@vmz\/vmz-linux-x64'\] is 'workspace:\*'/);
    assert.match(text, /engines\.node is '>=24\.12\.0'/);
    assert.match(text, /main tarball must not bundle native addons/);
});
