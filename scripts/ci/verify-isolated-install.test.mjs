/**
 * Fixtures for the isolated consumer install gate.
 */

import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { test } from 'node:test';
import { gzipSync } from 'node:zlib';

import {
    buildIsolatedEnv,
    buildPackument,
    expectedPlatformPackage,
    indexTarballs,
    runIsolatedInstall,
} from './verify-isolated-install.mjs';
import { MAIN_PACKAGE_NAME, PLATFORM_PACKAGES } from './verify-native-tarball.mjs';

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

function writeTarball(dir, file, manifest, extraFiles) {
    const files = { 'package.json': JSON.stringify(manifest), ...extraFiles };
    fs.writeFileSync(path.join(dir, file), buildTgz(files));
}

/** Builds a complete synthetic release candidate with one support dependency. */
function createCandidate(overrides = {}) {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'vmz-install-fixture-'));
    const version = overrides.version ?? '1.2.3';
    const optionalDependencies = {};
    for (const platform of PLATFORM_PACKAGES) {
        optionalDependencies[platform.name] = version;
        writeTarball(
            dir,
            `${platform.short}.tgz`,
            {
                name: platform.name,
                version,
                os: overrides.platformOs?.[platform.short] ?? platform.os,
                cpu: platform.cpu,
                main: platform.nodeFile,
                files: [platform.nodeFile],
            },
            { [platform.nodeFile]: Buffer.from(`native-${platform.short}`) },
        );
    }
    writeTarball(dir, 'commander.tgz', { name: '@vmz/commander', version, main: './index.js' }, { 'index.js': 'export {};\n' });
    writeTarball(
        dir,
        'vmz.tgz',
        {
            name: MAIN_PACKAGE_NAME,
            version,
            bin: { vmz: './bin/vmz.js' },
            dependencies: { '@vmz/commander': version },
            optionalDependencies,
            engines: { node: process.versions.node },
        },
        { 'bin/vmz.js': `#!/usr/bin/env node\nconsole.log('vmz ${version}');\n` },
    );
    return { dir, version };
}

test('packument points npm at the loopback tarball with integrity metadata', () => {
    const { dir, version } = createCandidate();
    try {
        const packages = indexTarballs(dir);
        const main = packages.get(`${MAIN_PACKAGE_NAME}@${version}`);
        assert.ok(main);
        const packument = buildPackument(main, 'http://127.0.0.1:9');
        const entry = packument.versions[version];
        assert.equal(entry.name, MAIN_PACKAGE_NAME);
        assert.equal(entry.dist.tarball, `http://127.0.0.1:9/tarballs/${encodeURIComponent(MAIN_PACKAGE_NAME)}-${version}.tgz`);
        assert.match(entry.dist.integrity, /^sha512-/);
        assert.match(entry.dist.shasum, /^[0-9a-f]{40}$/);
    } finally {
        fs.rmSync(dir, { recursive: true, force: true });
    }
});

test('isolated env strips workspace overrides and user npm configuration', () => {
    const tempDir = fs.mkdtempSync(path.join(os.tmpdir(), 'vmz-install-env-'));
    try {
        const env = buildIsolatedEnv({
            baseEnv: {
                PATH: 'x',
                VMZ_NATIVE_NODE: '/leak/native.node',
                VMZ_DIST: '/leak/dist',
                NODE_PATH: '/leak/node_modules',
                npm_config_registry: 'https://registry.example',
                npm_config_userconfig: '/leak/.npmrc',
            },
            tempDir,
            registryUrl: 'http://127.0.0.1:1234',
        });
        assert.equal(env.VMZ_NATIVE_NODE, undefined);
        assert.equal(env.VMZ_DIST, undefined);
        assert.equal(env.NODE_PATH, undefined);
        assert.equal(env.npm_config_registry, 'http://127.0.0.1:1234/');
        assert.equal(env.npm_config_userconfig, path.join(tempDir, 'user.npmrc'));
        assert.notEqual(env.npm_config_globalconfig, env.npm_config_userconfig);
    } finally {
        fs.rmSync(tempDir, { recursive: true, force: true });
    }
});

test('npm installs only the current platform package and runs the installed CLI', async () => {
    const { dir, version } = createCandidate();
    try {
        const result = await runIsolatedInstall({ tarballDir: dir, version });
        assert.equal(result.ok, true);
        assert.equal(result.platform, expectedPlatformPackage().short);
        assert.match(result.cliOutput, new RegExp(version.replace(/\./g, '\\.')));
    } finally {
        fs.rmSync(dir, { recursive: true, force: true });
    }
});

test('a candidate without the current platform package is rejected', async () => {
    const expected = expectedPlatformPackage();
    const { dir, version } = createCandidate();
    try {
        fs.rmSync(path.join(dir, `${expected.short}.tgz`));
        await assert.rejects(() => runIsolatedInstall({ tarballDir: dir, version }), /missing platform tarball/);
    } finally {
        fs.rmSync(dir, { recursive: true, force: true });
    }
});
