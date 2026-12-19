/**
 * Build `vmz-napi` and install the `.node` into the current-platform workspace package
 * (`packages/runtimes/vmz-<short>/` → npm name `@vmz/vmz-<short>`).
 *
 * Does NOT drop binaries into `packages/runtimes/vmz/` — the JS CLI package loads via
 * optionalDependencies / `require.resolve('@vmz/vmz-<short>')` only — loaded by `@vmz/vmz`.
 *
 * Usage: node scripts/build/napi.mjs [--release] [--target <triple>] [--skip-build]
 * `--skip-build` installs an artifact built elsewhere (Linux GNU builds come from the
 * pinned manylinux_2_28 container, see scripts/build/linux-glibc-build.sh).
 * Skip:  VMZ_SKIP_NAPI=1  (publish job already has matrix artifacts)
 */

import { spawnSync } from 'node:child_process';
import { copyFileSync, existsSync, mkdirSync, readFileSync, readdirSync, unlinkSync, writeFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..');
const release = process.argv.includes('--release');
const profile = release ? 'release' : 'debug';
// `--skip-build` only installs the artifact already built (e.g. from the glibc 2.28 container).
const skipBuild = process.argv.includes('--skip-build');

// Published binaries must not specialize for the build host's CPU.
const rustflags = `${process.env.RUSTFLAGS ?? ''} ${process.env.CARGO_ENCODED_RUSTFLAGS ?? ''}`;
if (/target-cpu=native/i.test(rustflags)) {
    console.error('napi: RUSTFLAGS must not contain target-cpu=native (published binaries target the generic CPU)');
    process.exit(1);
}

// Optional `--target <triple>` for cross-compilation (e.g. x86_64-apple-darwin on macOS arm64 host).
// When set, cargo build is passed `--target`, artifacts land in target/<triple>/<profile>/,
// and platform info is derived from the target triple (not process.arch).
const targetTriple = (() => {
    const idx = process.argv.indexOf('--target');
    if (idx !== -1 && process.argv[idx + 1]) return process.argv[idx + 1];
    return '';
})();

if (process.env.VMZ_SKIP_NAPI === '1' || process.env.VMZ_SKIP_NAPI === 'true') {
    console.log('napi: skip (VMZ_SKIP_NAPI)');
    process.exit(0);
}

/** @returns {{ triple: string, short: string, os: string[], cpu: string[] }} */
function platformInfo() {
    // Cross-compile: derive from --target triple instead of host process.arch.
    if (targetTriple) {
        const known = {
            'x86_64-apple-darwin': { triple: 'darwin-x64', short: 'darwin-x64', os: ['darwin'], cpu: ['x64'] },
            'aarch64-apple-darwin': { triple: 'darwin-arm64', short: 'darwin-arm64', os: ['darwin'], cpu: ['arm64'] },
            'x86_64-pc-windows-msvc': { triple: 'win32-x64-msvc', short: 'win32-x64', os: ['win32'], cpu: ['x64'] },
            'aarch64-pc-windows-msvc': { triple: 'win32-arm64-msvc', short: 'win32-arm64', os: ['win32'], cpu: ['arm64'] },
            'x86_64-unknown-linux-gnu': { triple: 'linux-x64-gnu', short: 'linux-x64', os: ['linux'], cpu: ['x64'] },
            'aarch64-unknown-linux-gnu': { triple: 'linux-arm64-gnu', short: 'linux-arm64', os: ['linux'], cpu: ['arm64'] },
        };
        if (known[targetTriple]) return known[targetTriple];
    }
    const { platform, arch } = process;
    if (platform === 'win32' && arch === 'x64') {
        return { triple: 'win32-x64-msvc', short: 'win32-x64', os: ['win32'], cpu: ['x64'] };
    }
    if (platform === 'win32' && arch === 'arm64') {
        return { triple: 'win32-arm64-msvc', short: 'win32-arm64', os: ['win32'], cpu: ['arm64'] };
    }
    if (platform === 'darwin' && arch === 'arm64') {
        return { triple: 'darwin-arm64', short: 'darwin-arm64', os: ['darwin'], cpu: ['arm64'] };
    }
    if (platform === 'darwin' && arch === 'x64') {
        return { triple: 'darwin-x64', short: 'darwin-x64', os: ['darwin'], cpu: ['x64'] };
    }
    if (platform === 'linux' && arch === 'x64') {
        return { triple: 'linux-x64-gnu', short: 'linux-x64', os: ['linux'], cpu: ['x64'] };
    }
    if (platform === 'linux' && arch === 'arm64') {
        return { triple: 'linux-arm64-gnu', short: 'linux-arm64', os: ['linux'], cpu: ['arm64'] };
    }
    const triple = `${platform}-${arch}`;
    return { triple, short: triple, os: [platform], cpu: [arch] };
}

const cargoArgs = ['build', '--manifest-path', path.join(root, 'Cargo.toml'), '-p', 'vmz-napi', '--locked'];
if (release) cargoArgs.push('--release');
if (targetTriple) cargoArgs.push('--target', targetTriple);

if (skipBuild) {
    console.log('napi: skip cargo build (--skip-build); installing existing artifact');
} else {
    console.log(`cargo ${cargoArgs.join(' ')}`);
    const build = spawnSync('cargo', cargoArgs, { cwd: root, stdio: 'inherit' });
    if (build.status !== 0) {
        process.exit(build.status ?? 1);
    }
}

// Cross-compile: artifacts live under target/<triple>/<profile>/
const targetDir = targetTriple
    ? path.join(root, 'target', targetTriple, profile)
    : path.join(root, 'target', profile);
const stem = 'vmz_napi';
const candidates = [];
if (process.platform === 'win32') {
    candidates.push(`${stem}.dll`, `${stem}.node`);
} else if (process.platform === 'darwin') {
    candidates.push(`lib${stem}.dylib`, `${stem}.dylib`, `lib${stem}.so`, `${stem}.so`, `${stem}.node`);
} else {
    candidates.push(`lib${stem}.so`, `${stem}.so`, `${stem}.node`);
}

let artifact = null;
for (const name of candidates) {
    const p = path.join(targetDir, name);
    if (existsSync(p)) {
        artifact = p;
        break;
    }
}

if (!artifact) {
    const deps = path.join(targetDir, 'deps');
    if (existsSync(deps)) {
        for (const name of readdirSync(deps)) {
            const base = name.replace(/^lib/, '');
            if (
                (name === stem || name.startsWith(`${stem}.`) || base.startsWith(`${stem}.`) || name.startsWith(`lib${stem}.`)) &&
                (name.endsWith('.dll') || name.endsWith('.so') || name.endsWith('.dylib') || name.endsWith('.node'))
            ) {
                artifact = path.join(deps, name);
                break;
            }
        }
    }
}

if (!artifact) {
    console.error(`Could not find lib${stem} / ${stem} .{dll,so,dylib,node} under ${targetDir}`);
    process.exit(1);
}

const plat = platformInfo();
const outDir = path.join(root, 'packages', 'runtimes', `vmz-${plat.short}`);
mkdirSync(outDir, { recursive: true });

const pkgJsonPath = path.join(outDir, 'package.json');
const binaryName = `vmz.${plat.triple}.node`;
if (!existsSync(pkgJsonPath)) {
    writeFileSync(
        pkgJsonPath,
        `${JSON.stringify(
            {
                name: `@vmz/vmz-${plat.short}`,
                version: '0.1.0',
                private: true,
                description: `VMZ native N-API addon for @vmz/vmz (${plat.short})`,
                license: 'MIT',
                os: plat.os,
                cpu: plat.cpu,
                main: binaryName,
                // One binary, platform-named — never also ship plain `vmz.node` (size + confuse errors).
                files: [binaryName, 'README.md'],
            },
            null,
            4,
        )}\n`,
    );
} else {
    // Keep name/main/files aligned with the triple-named binary and @vmz/vmz-* publish face.
    try {
        const pkg = JSON.parse(readFileSync(pkgJsonPath, 'utf8'));
        pkg.name = `@vmz/vmz-${plat.short}`;
        pkg.description = `VMZ native N-API addon for @vmz/vmz (${plat.short})`;
        pkg.main = binaryName;
        pkg.files = [binaryName, 'README.md'];
        writeFileSync(pkgJsonPath, `${JSON.stringify(pkg, null, 4)}\n`);
    } catch {
        /* ignore */
    }
}

const destNamed = path.join(outDir, binaryName);
const destPlain = path.join(outDir, 'vmz.node');
copyFileSync(artifact, destNamed);
// Drop legacy plain twin if a prior build left it.
if (existsSync(destPlain)) {
    try {
        unlinkSync(destPlain);
    } catch {
        /* ignore */
    }
}
console.log(`Copied ${artifact}`);
console.log(` → ${destNamed}`);
console.log(`Platform package: @vmz/vmz-${plat.short} (${outDir})`);
