/**
 * Isolated consumer install check for release candidate tarballs.
 *
 * `verify-native-tarball.mjs` proves the packed bytes; this gate proves the
 * candidate behaves like a published release when installed by npm outside the
 * workspace:
 *  - serves every tarball in the directory from a loopback npm registry so the
 *    install needs no network and no prior publish;
 *  - installs `@vmz/vmz@<version>` into an empty temp directory with VMZ
 *    overrides (`VMZ_NATIVE_NODE`, `NODE_PATH`, `npm_config_*`) removed;
 *  - asserts npm selected exactly the current platform package, its `.node`
 *    bytes equal the tarball, and the installed CLI answers `--version`.
 *
 * Usage:
 *   node scripts/ci/verify-isolated-install.mjs --tarballs dist/tarballs --version X.Y.Z
 */

import { spawn } from 'node:child_process';
import { createHash } from 'node:crypto';
import fs from 'node:fs';
import http from 'node:http';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

import { MAIN_PACKAGE_NAME, PLATFORM_PACKAGES, readTarballEntries, sha256Hex } from './verify-native-tarball.mjs';

function integrityFor(buffer) {
    return `sha512-${createHash('sha512').update(buffer).digest('base64')}`;
}

function shasumFor(buffer) {
    return createHash('sha1').update(buffer).digest('hex');
}

/** Registry identity matches what `pnpm publish` advertises via publishConfig.name. */
export function publishedName(manifest) {
    return manifest.publishConfig?.name ?? manifest.name;
}

/** Reads every `.tgz` in `tarballDir` and indexes it by `name@version`. */
export function indexTarballs(tarballDir) {
    const packages = new Map();
    for (const file of fs.readdirSync(tarballDir)) {
        if (!file.endsWith('.tgz')) continue;
        const buffer = fs.readFileSync(path.join(tarballDir, file));
        const entries = readTarballEntries(buffer);
        const manifestBuffer = entries.get('package.json');
        if (!manifestBuffer) continue;
        const manifest = JSON.parse(manifestBuffer.toString('utf8'));
        if (!manifest.name || !manifest.version) continue;
        const name = publishedName(manifest);
        const key = `${name}@${manifest.version}`;
        packages.set(key, { name, version: manifest.version, manifest, entries, buffer, file });
    }
    return packages;
}

/** Builds the minimal npm packument npm needs for install resolution. */
export function buildPackument(pkg, baseUrl) {
    const version = {
        ...pkg.manifest,
        name: pkg.name,
        _id: `${pkg.name}@${pkg.version}`,
        dist: {
            tarball: `${baseUrl}/tarballs/${encodeURIComponent(pkg.name)}-${pkg.version}.tgz`,
            integrity: integrityFor(pkg.buffer),
            shasum: shasumFor(pkg.buffer),
        },
    };
    return { name: pkg.name, 'dist-tags': { latest: pkg.version }, versions: { [pkg.version]: version } };
}

function startRegistry(packages) {
    const tarballs = new Map();
    for (const pkg of packages.values()) {
        tarballs.set(`${pkg.name}-${pkg.version}.tgz`, pkg.buffer);
    }
    const server = http.createServer((req, res) => {
        const url = new URL(req.url || '/', 'http://127.0.0.1');
        const baseUrl = `http://127.0.0.1:${server.address().port}`;
        if (url.pathname.startsWith('/tarballs/')) {
            const file = decodeURIComponent(url.pathname.slice('/tarballs/'.length));
            const buffer = tarballs.get(file);
            if (!buffer) {
                res.writeHead(404, { 'content-type': 'application/json' });
                res.end(JSON.stringify({ error: 'Not found' }));
                return;
            }
            res.writeHead(200, { 'content-type': 'application/octet-stream', 'content-length': buffer.length });
            res.end(buffer);
            return;
        }
        const name = decodeURIComponent(url.pathname).replace(/^\/+/, '');
        const matches = [...packages.values()].filter((pkg) => pkg.name === name);
        if (matches.length === 0) {
            res.writeHead(404, { 'content-type': 'application/json' });
            res.end(JSON.stringify({ error: 'Not found' }));
            return;
        }
        const versions = {};
        const distTags = {};
        for (const pkg of matches) {
            const packument = buildPackument(pkg, baseUrl);
            Object.assign(versions, packument.versions);
            distTags.latest = pkg.version;
        }
        res.writeHead(200, { 'content-type': 'application/json' });
        res.end(JSON.stringify({ name, 'dist-tags': distTags, versions }));
        return;
    });
    return new Promise((resolve, reject) => {
        server.once('error', reject);
        server.listen(0, '127.0.0.1', () => resolve(server));
    });
}

/**
 * Builds the npm/CLI environment for an isolated install: workspace overrides
 * and user npm config cannot leak in.
 */
export function buildIsolatedEnv({ baseEnv = process.env, tempDir, registryUrl }) {
    const env = {};
    for (const [key, value] of Object.entries(baseEnv)) {
        if (value === undefined) continue;
        if (/^VMZ_/i.test(key)) continue;
        if (/^npm_/i.test(key)) continue;
        if (key === 'NODE_PATH' || key === 'NODE_OPTIONS' || key === 'PNPM_HOME') continue;
        env[key] = value;
    }
    const userConfig = path.join(tempDir, 'user.npmrc');
    const globalConfig = path.join(tempDir, 'global.npmrc');
    fs.writeFileSync(userConfig, '');
    fs.writeFileSync(globalConfig, '');
    env.npm_config_registry = `${registryUrl}/`;
    env.npm_config_cache = path.join(tempDir, 'npm-cache');
    env.npm_config_userconfig = userConfig;
    env.npm_config_globalconfig = globalConfig;
    env.npm_config_audit = 'false';
    env.npm_config_fund = 'false';
    env.npm_config_update_notifier = 'false';
    return env;
}

/** Resolves the platform package npm must select for `platform`/`arch`. */
export function expectedPlatformPackage(platform = process.platform, arch = process.arch) {
    const short = `${platform}-${arch}`;
    const found = PLATFORM_PACKAGES.find((entry) => entry.short === short);
    if (!found) throw new Error(`no VMZ platform package for ${platform}-${arch}`);
    return found;
}

function runProcess(command, args, options, timeoutMs = 180_000) {
    return new Promise((resolve, reject) => {
        const child = spawn(command, args, { ...options, stdio: ['ignore', 'pipe', 'pipe'] });
        let stdout = '';
        let stderr = '';
        const timer = setTimeout(() => {
            child.kill();
            reject(new Error(`${command} ${args.join(' ')} timed out after ${timeoutMs}ms`));
        }, timeoutMs);
        child.stdout.on('data', (chunk) => {
            stdout += String(chunk);
        });
        child.stderr.on('data', (chunk) => {
            stderr += String(chunk);
        });
        child.once('error', (error) => {
            clearTimeout(timer);
            reject(error);
        });
        child.once('close', (status) => {
            clearTimeout(timer);
            resolve({ status, stdout, stderr });
        });
    });
}

async function runNpm(args, options) {
    const npmCli = path.join(path.dirname(process.execPath), 'node_modules', 'npm', 'bin', 'npm-cli.js');
    const command = fs.existsSync(npmCli) ? process.execPath : process.platform === 'win32' ? 'npm.cmd' : 'npm';
    const commandArgs = fs.existsSync(npmCli) ? [npmCli, ...args] : args;
    const result = await runProcess(command, commandArgs, {
        ...options,
        shell: fs.existsSync(npmCli) ? false : process.platform === 'win32',
    });
    if (result.status !== 0) {
        throw new Error(`npm ${args.join(' ')} exited ${result.status}\n${(result.stdout || '').slice(-2000)}\n${(result.stderr || '').slice(-2000)}`);
    }
    return result;
}

/**
 * Installs the candidate tarball directory into an isolated temp consumer and
 * verifies platform selection, native bytes, and the installed CLI.
 */
export async function runIsolatedInstall({ tarballDir, version, baseEnv = process.env }) {
    const packages = indexTarballs(tarballDir);
    const main = packages.get(`${MAIN_PACKAGE_NAME}@${version}`);
    if (!main) throw new Error(`missing main tarball for ${MAIN_PACKAGE_NAME}@${version}`);
    const expected = expectedPlatformPackage();
    const platformPkg = packages.get(`${expected.name}@${version}`);
    if (!platformPkg) throw new Error(`missing platform tarball for ${expected.name}@${version}`);

    const server = await startRegistry(packages);
    const tempDir = fs.mkdtempSync(path.join(os.tmpdir(), 'vmz-isolated-install-'));
    try {
        fs.writeFileSync(path.join(tempDir, 'package.json'), JSON.stringify({ name: 'vmz-isolated-consumer', private: true, type: 'module' }));
        const registryUrl = `http://127.0.0.1:${server.address().port}`;
        const env = buildIsolatedEnv({ baseEnv: { ...baseEnv, VMZ_NATIVE_NODE: path.join(tempDir, 'forbidden.node') }, tempDir, registryUrl });
        await runNpm(
            ['install', `${MAIN_PACKAGE_NAME}@${version}`, '--ignore-scripts', '--no-audit', '--no-fund', '--loglevel=error'],
            { cwd: tempDir, env },
        );

        const installedMain = path.join(tempDir, 'node_modules', ...MAIN_PACKAGE_NAME.split('/'));
        const installedManifest = JSON.parse(fs.readFileSync(path.join(installedMain, 'package.json'), 'utf8'));
        if (installedManifest.version !== version) {
            throw new Error(`${MAIN_PACKAGE_NAME} installed version ${installedManifest.version}, expected ${version}`);
        }

        const scopeDir = path.join(tempDir, 'node_modules', '@vmz');
        const installedPlatforms = fs
            .readdirSync(scopeDir)
            .filter((entry) => entry.startsWith('vmz-') && entry !== 'vmz-skills' && fs.existsSync(path.join(scopeDir, entry, 'package.json')))
            .filter((entry) =>
                PLATFORM_PACKAGES.some((platform) => platform.name === `@vmz/${entry}`),
            );
        if (installedPlatforms.length !== 1 || installedPlatforms[0] !== `vmz-${expected.short}`) {
            throw new Error(`npm installed platform packages [${installedPlatforms.join(', ')}], expected only vmz-${expected.short}`);
        }

        const nodePath = path.join(scopeDir, `vmz-${expected.short}`, expected.nodeFile);
        if (!fs.existsSync(nodePath)) throw new Error(`installed platform package missing ${expected.nodeFile}`);
        const installedBytes = fs.readFileSync(nodePath);
        const tarballBytes = platformPkg.entries.get(expected.nodeFile);
        if (!tarballBytes) throw new Error(`platform tarball missing ${expected.nodeFile}`);
        if (sha256Hex(installedBytes) !== sha256Hex(tarballBytes)) {
            throw new Error(`${expected.nodeFile} bytes differ from the platform tarball`);
        }

        const realMain = fs.realpathSync(installedMain);
        const realTemp = fs.realpathSync(tempDir);
        if (!realMain.startsWith(realTemp + path.sep)) {
            throw new Error(`installed package resolves outside the isolated consumer: ${realMain}`);
        }

        const cli = path.join(installedMain, 'bin', 'vmz.js');
        const cliResult = await runProcess(process.execPath, [cli, '--version'], { cwd: tempDir, env }, 60_000);
        if (cliResult.status !== 0) {
            throw new Error(`installed vmz --version exited ${cliResult.status}: ${cliResult.stderr || cliResult.stdout}`);
        }
        if (!/\bvmz\b/i.test(String(cliResult.stdout || ''))) {
            throw new Error(`installed vmz --version output '${String(cliResult.stdout || '').trim()}' is not the vmz CLI banner`);
        }

        return {
            ok: true,
            version,
            platform: expected.short,
            nodeSha256: sha256Hex(installedBytes),
            cliOutput: String(cliResult.stdout || '').trim(),
        };
    } finally {
        server.close();
        fs.rmSync(tempDir, { recursive: true, force: true });
    }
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
    const version = option('--version');
    if (!tarballDir || !version) {
        console.error('usage: node scripts/ci/verify-isolated-install.mjs --tarballs <dir> --version X.Y.Z');
        process.exit(2);
    }
    try {
        const result = await runIsolatedInstall({ tarballDir: path.resolve(tarballDir), version });
        console.log(`verify-isolated-install: @vmz/vmz@${result.version} installed in isolation for ${result.platform} (${result.nodeSha256.slice(0, 12)})`);
    } catch (error) {
        console.error(`verify-isolated-install FAIL: ${error instanceof Error ? error.message : String(error)}`);
        process.exit(1);
    }
}
