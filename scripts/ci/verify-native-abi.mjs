/**
 * Native addon ABI contract gate.
 *
 * The published `.node` binaries must be provably loadable on the minimum
 * supported runtime of each platform:
 *   - Linux GNU x64 / arm64 : glibc 2.28, allowlisted NEEDED libraries, no RPATH/RUNPATH
 *   - macOS x64 / arm64     : minos 10.15 / 11.0, allowlisted system dylibs, no LC_RPATH
 *   - Windows x64 / arm64   : PE machine matches, OS/UCRT/VC imports only
 *
 * Symbol versions are checked against the ELF `.gnu.version_r` table (the
 * authoritative link-time requirement), and offending undefined symbols are
 * listed as evidence, so a regression names library + symbol + version.
 *
 * Usage:
 *   node scripts/ci/verify-native-abi.mjs dist/native-flat
 *   node scripts/ci/verify-native-abi.mjs packages/runtimes/vmz-linux-x64
 *   node scripts/ci/verify-native-abi.mjs file.node --json
 *
 * Exits 1 on any violation.
 */

import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..');

/** Maximum glibc symbol version accepted for Linux GNU releases. */
export const GLIBC_MAX = [2, 28];

/** Undefined symbol versions accepted for Linux GNU releases. */
export const LINUX_ALLOWED_NEEDED = [
    'libc.so.6',
    // The glibc dynamic loader may be recorded as NEEDED by newer linkers. It is part of the
    // minimum glibc runtime itself (not an extra system dependency), and its symbol versions are
    // still checked against GLIBC_2.28 above.
    'ld-linux-x86-64.so.2',
    'ld-linux-aarch64.so.1',
    'libm.so.6',
    'libgcc_s.so.1',
    'libdl.so.2',
    'libpthread.so.0',
    'librt.so.1',
];

/** Minimum macOS deployment target per architecture. */
export const MACOS_MIN_VERSION = {
    'darwin-x64': [10, 15, 0],
    'darwin-arm64': [11, 0, 0],
};

/** System dylibs a Rust N-API addon may link against on macOS. */
export const MACOS_ALLOWED_DYLIB = [
    /^\/usr\/lib\/libSystem\.B\.dylib$/,
    /^\/usr\/lib\/libc\+\+\.1\.dylib$/,
    /^\/usr\/lib\/libobjc\.A\.dylib$/,
    /^\/usr\/lib\/libresolv\.9\.dylib$/,
    /^\/usr\/lib\/libiconv\.2\.dylib$/,
    /^\/System\/Library\//,
];

/** Windows system DLLs (OS components, UCRT and VC runtime). */
export const PE_ALLOWED_IMPORTS = new Set([
    'kernel32.dll',
    'ntdll.dll',
    'advapi32.dll',
    'bcrypt.dll',
    'bcryptprimitives.dll',
    'crypt32.dll',
    'dbghelp.dll',
    'gdi32.dll',
    'iphlpapi.dll',
    'ole32.dll',
    'oleaut32.dll',
    'psapi.dll',
    'rpcrt4.dll',
    'secur32.dll',
    'shell32.dll',
    'shlwapi.dll',
    'ucrtbase.dll',
    'user32.dll',
    'userenv.dll',
    'vcruntime140.dll',
    'vcruntime140_1.dll',
    'version.dll',
    'winhttp.dll',
    'winmm.dll',
    'ws2_32.dll',
]);

/** Map cargo-style target triple in the file name to the contract target. */
export const TRIPLE_TARGETS = {
    'linux-x64-gnu': 'linux-x64',
    'linux-arm64-gnu': 'linux-arm64',
    'win32-x64-msvc': 'win32-x64',
    'win32-arm64-msvc': 'win32-arm64',
    'darwin-x64': 'darwin-x64',
    'darwin-arm64': 'darwin-arm64',
};

const ELF_MACHINE = {
    'linux-x64': 'Advanced Micro Devices X86-64',
    'linux-arm64': 'AArch64',
};

const MACHO_CPU = {
    'darwin-x64': 0x01000007,
    'darwin-arm64': 0x0100000c,
};

const PE_MACHINE = {
    'win32-x64': 0x8664,
    'win32-arm64': 0xaa64,
};

/** Parses `2.28` / `GLIBC_2.28` into a numeric tuple. Returns null when not version shaped. */
export function parseNumericVersion(text) {
    const match = /(\d+)(?:\.(\d+))?(?:\.(\d+))?/.exec(String(text));
    if (!match) return null;
    return [Number(match[1]), Number(match[2] ?? 0), Number(match[3] ?? 0)];
}

/** Lexicographic tuple comparison over the shorter length. */
export function compareVersion(a, b) {
    const length = Math.max(a.length, b.length);
    for (let i = 0; i < length; i += 1) {
        const left = a[i] ?? 0;
        const right = b[i] ?? 0;
        if (left !== right) return left < right ? -1 : 1;
    }
    return 0;
}

/** Target id from `vmz.<triple>.node`; null when the name is not a native addon. */
export function targetFromFilename(file) {
    const base = path.basename(file);
    const match = /^vmz\.(.+)\.node$/.exec(base);
    if (!match) return { triple: null, target: null };
    const triple = match[1];
    return { triple, target: TRIPLE_TARGETS[triple] ?? null };
}

/** Parses `readelf -h --wide` output. */
export function parseElfHeader(text) {
    const elfClass = /^\s*Class:\s+(\S+)/m.exec(text)?.[1] ?? '';
    const machine = /^\s*Machine:\s+(.+?)\s*$/m.exec(text)?.[1] ?? '';
    return { elfClass, machine };
}

/** Parses `readelf -d --wide` output. */
export function parseElfDynamic(text) {
    const needed = [];
    const rpath = [];
    const runpath = [];
    for (const line of text.split(/\r?\n/)) {
        const neededMatch = /\(NEEDED\).*Shared library:\s+\[([^\]]+)\]/.exec(line);
        if (neededMatch) needed.push(neededMatch[1]);
        const rpathMatch = /\(RPATH\).*Library rpath:\s+\[([^\]]*)\]/.exec(line);
        if (rpathMatch) rpath.push(rpathMatch[1]);
        const runpathMatch = /\(RUNPATH\).*Library runpath:\s+\[([^\]]*)\]/.exec(line);
        if (runpathMatch) runpath.push(runpathMatch[1]);
    }
    return { needed, rpath, runpath };
}

/**
 * Parses `readelf -V --wide`: returns `{ versionNeeds, undefinedSymbols }`.
 * Only the `.gnu.version_r` section is read so version definitions never leak in.
 */
export function parseElfVersionInfo(text) {
    const versionNeeds = [];
    const needsIndex = text.indexOf('Version needs section');
    if (needsIndex === -1) return { versionNeeds, undefinedSymbols: [] };

    const needsSlice = text
        .slice(needsIndex)
        .split(/Version symbols section|Version definition section/)[0];
    let current = null;
    for (const line of needsSlice.split(/\r?\n/)) {
        const fileMatch = /File:\s+(\S+)/.exec(line);
        if (fileMatch) {
            current = { file: fileMatch[1], versions: [] };
            versionNeeds.push(current);
            continue;
        }
        const nameMatch = /^\s*0x[0-9a-fA-F]+:\s+Name:\s+(\S+)\s+Flags:/.exec(line);
        if (nameMatch && current) {
            current.versions.push(nameMatch[1]);
            continue;
        }
        const shortNameMatch = /^\s*[0-9a-fA-F]+:\s+Name:\s+(\S+)\s+Flags:/.exec(line);
        if (shortNameMatch && current) current.versions.push(shortNameMatch[1]);
    }

    const undefinedSymbols = [];
    let inSymbols = false;
    for (const line of text.split(/\r?\n/)) {
        if (/Symbol table '\.dynsym'|Version symbols section/.test(line)) {
            inSymbols = true;
            continue;
        }
        if (/Version definition section|Version needs section/.test(line)) {
            inSymbols = false;
            continue;
        }
        if (!inSymbols) continue;
        const symbolMatch = /\sUND\s+(\S+?)@@?([A-Za-z][A-Za-z0-9_.]*)(?:\s|$)/.exec(line);
        if (symbolMatch) {
            undefinedSymbols.push({ name: symbolMatch[1], version: symbolMatch[2] });
        }
    }
    return { versionNeeds, undefinedSymbols };
}

/** Parses undefined versioned entries from `readelf --dyn-syms --wide` output. */
export function parseElfDynSyms(text) {
    const undefinedSymbols = [];
    for (const line of text.split(/\r?\n/)) {
        const match = /\sUND\s+(\S+?)@@?([A-Za-z][A-Za-z0-9_.]*)(?:\s|$)/.exec(line);
        if (match) undefinedSymbols.push({ name: match[1], version: match[2] });
    }
    return undefinedSymbols;
}

/** Checks whether one ELF symbol version requirement satisfies the contract. */
export function checkElfVersion(file, version) {
    if (version === 'GLIBC_PRIVATE') {
        return `ELF version requirement GLIBC_PRIVATE is forbidden (${file})`;
    }
    if (version.startsWith('GLIBC_')) {
        const parsed = parseNumericVersion(version);
        if (!parsed) return `unparsable GLIBC version requirement '${version}' (${file})`;
        if (parsed[0] !== 2 || compareVersion(parsed, GLIBC_MAX) > 0) {
            return `glibc requirement ${version} exceeds GLIBC_${GLIBC_MAX[0]}.${GLIBC_MAX[1]} (${file})`;
        }
        return null;
    }
    if (version.startsWith('GCC_')) {
        if (file !== 'libgcc_s.so.1') {
            return `GCC_* version requirement on unexpected library ${file}: ${version}`;
        }
        const parsed = parseNumericVersion(version);
        if (!parsed || parsed[0] > 4 || (parsed[0] === 4 && parsed[1] > 8)) {
            return `libgcc requirement ${version} exceeds GCC_4.8 (${file})`;
        }
        return null;
    }
    return `unregistered symbol version requirement ${version} (${file})`;
}

/** Evaluates the parsed ELF facts against the Linux contract. */
export function evaluateLinux(facts, target) {
    const errors = [];
    if (facts.elfClass !== 'ELF64') {
        errors.push(`expected ELF64, got ${facts.elfClass || 'unknown'}`);
    }
    const expectedMachine = ELF_MACHINE[target];
    if (facts.machine !== expectedMachine) {
        errors.push(`ELF machine mismatch: expected '${expectedMachine}', got '${facts.machine}'`);
    }
    for (const lib of facts.needed) {
        if (!LINUX_ALLOWED_NEEDED.includes(lib)) {
            errors.push(`NEEDED library not in allowlist: ${lib}`);
        }
    }
    for (const entry of facts.rpath) errors.push(`RPATH is forbidden: ${entry}`);
    for (const entry of facts.runpath) errors.push(`RUNPATH is forbidden: ${entry}`);
    for (const need of facts.versionNeeds) {
        for (const version of need.versions) {
            const violation = checkElfVersion(need.file, version);
            if (!violation) continue;
            const offenders = facts.undefinedSymbols
                .filter((symbol) => symbol.version === version)
                .map((symbol) => symbol.name);
            const evidence = offenders.length > 0 ? `; symbols: ${offenders.join(', ')}` : '';
            errors.push(`${violation}${evidence}`);
        }
    }
    return errors;
}

/** Parses a thin 64-bit little-endian Mach-O buffer. */
export function parseMachO(bytes) {
    if (bytes.length < 32) throw new Error('file too small for Mach-O header');
    const magic = bytes.readUInt32LE(0);
    if (magic === 0xcafebabe || magic === 0xcafebabf) {
        throw new Error('fat/universal Mach-O is not allowed; ship one thin slice per platform package');
    }
    if (magic !== 0xfeedfacf) {
        throw new Error(`unexpected Mach-O magic 0x${magic.toString(16)}`);
    }
    const cputype = bytes.readUInt32LE(4);
    const ncmds = bytes.readUInt32LE(16);
    let offset = 32;
    let minos = null;
    const dylibs = [];
    const rpaths = [];

    const readCString = (start) => {
        let end = start;
        while (end < bytes.length && bytes[end] !== 0) end += 1;
        return bytes.toString('latin1', start, end);
    };

    for (let i = 0; i < ncmds; i += 1) {
        if (offset + 8 > bytes.length) throw new Error('Mach-O load command out of bounds');
        const cmd = bytes.readUInt32LE(offset);
        const cmdsize = bytes.readUInt32LE(offset + 4);
        if (cmdsize < 8 || offset + cmdsize > bytes.length) {
            throw new Error(`Mach-O load command ${cmd} has invalid size ${cmdsize}`);
        }
        if (cmd === 0x0c || cmd === 0x80000018) {
            // LC_LOAD_DYLIB / LC_LOAD_WEAK_DYLIB
            const nameOffset = bytes.readUInt32LE(offset + 8);
            dylibs.push(readCString(offset + nameOffset));
        } else if (cmd === 0x32) {
            // LC_BUILD_VERSION
            const raw = bytes.readUInt32LE(offset + 12);
            minos = [(raw >>> 16) & 0xffff, (raw >>> 8) & 0xff, raw & 0xff];
        } else if (cmd === 0x24) {
            // LC_VERSION_MIN_MACOSX
            const raw = bytes.readUInt32LE(offset + 8);
            minos = [(raw >>> 16) & 0xffff, (raw >>> 8) & 0xff, raw & 0xff];
        } else if (cmd === 0x8000001c) {
            // LC_RPATH
            const pathOffset = bytes.readUInt32LE(offset + 8);
            rpaths.push(readCString(offset + pathOffset));
        }
        offset += cmdsize;
    }
    return { magic, cputype, minos, dylibs, rpaths };
}

/** Evaluates the parsed Mach-O facts against the macOS contract. */
export function evaluateMachO(facts, target) {
    const errors = [];
    const expectedCpu = MACHO_CPU[target];
    if (facts.cputype !== expectedCpu) {
        errors.push(
            `Mach-O cputype mismatch: expected 0x${expectedCpu.toString(16)}, got 0x${facts.cputype.toString(16)}`,
        );
    }
    const minAllowed = MACOS_MIN_VERSION[target];
    if (!facts.minos) {
        errors.push('Mach-O has no LC_BUILD_VERSION / LC_VERSION_MIN_MACOSX deployment target');
    } else if (compareVersion(facts.minos, minAllowed) > 0) {
        errors.push(
            `macOS deployment target ${facts.minos.join('.')} exceeds ${minAllowed.join('.')}`,
        );
    }
    for (const dylib of facts.dylibs) {
        if (!MACOS_ALLOWED_DYLIB.some((pattern) => pattern.test(dylib))) {
            errors.push(`dylib not in allowlist: ${dylib}`);
        }
    }
    for (const rpath of facts.rpaths) errors.push(`LC_RPATH is forbidden: ${rpath}`);
    return errors;
}

/** Parses PE32+ headers, machine and import DLL names. */
export function parsePe(bytes) {
    if (bytes.length < 0x40 || bytes.toString('latin1', 0, 2) !== 'MZ') {
        throw new Error('missing MZ header');
    }
    const peOffset = bytes.readUInt32LE(0x3c);
    if (peOffset + 24 > bytes.length || bytes.toString('latin1', peOffset, peOffset + 4) !== 'PE\0\0') {
        throw new Error('missing PE signature');
    }
    const machine = bytes.readUInt16LE(peOffset + 4);
    const sectionCount = bytes.readUInt16LE(peOffset + 6);
    const optionalSize = bytes.readUInt16LE(peOffset + 20);
    const optionalOffset = peOffset + 24;
    if (optionalSize < 2 || optionalOffset + optionalSize > bytes.length) {
        throw new Error('optional header out of bounds');
    }
    const optionalMagic = bytes.readUInt16LE(optionalOffset);
    if (optionalMagic !== 0x20b) {
        throw new Error(`expected PE32+ optional header 0x20b, got 0x${optionalMagic.toString(16)}`);
    }
    const importRva = bytes.readUInt32LE(optionalOffset + 112 + 8);
    const sectionTable = optionalOffset + optionalSize;
    const sections = [];
    for (let i = 0; i < sectionCount; i += 1) {
        const at = sectionTable + i * 40;
        if (at + 40 > bytes.length) throw new Error('section table out of bounds');
        sections.push({
            virtualAddress: bytes.readUInt32LE(at + 12),
            rawSize: bytes.readUInt32LE(at + 16),
            rawPointer: bytes.readUInt32LE(at + 20),
        });
    }
    const rvaToOffset = (rva) => {
        for (const section of sections) {
            if (rva >= section.virtualAddress && rva < section.virtualAddress + section.rawSize) {
                return section.rawPointer + (rva - section.virtualAddress);
            }
        }
        return null;
    };
    const readCStringAt = (offset) => {
        let end = offset;
        while (end < bytes.length && bytes[end] !== 0) end += 1;
        return bytes.toString('latin1', offset, end);
    };
    const imports = [];
    if (importRva !== 0) {
        const importOffset = rvaToOffset(importRva);
        if (importOffset === null) throw new Error('import directory RVA is not mapped by any section');
        let descriptor = importOffset;
        for (let guard = 0; guard < 4096; guard += 1) {
            if (descriptor + 20 > bytes.length) throw new Error('import descriptor out of bounds');
            const nameRva = bytes.readUInt32LE(descriptor + 12);
            const other = bytes.readUInt32LE(descriptor);
            if (nameRva === 0 && other === 0) break;
            const nameOffset = rvaToOffset(nameRva);
            if (nameOffset === null) throw new Error(`import name RVA 0x${nameRva.toString(16)} unmapped`);
            imports.push(readCStringAt(nameOffset));
            descriptor += 20;
        }
    }
    return { machine, imports };
}

/** Evaluates the parsed PE facts against the Windows contract. */
export function evaluatePe(facts, target) {
    const errors = [];
    const expectedMachine = PE_MACHINE[target];
    if (facts.machine !== expectedMachine) {
        errors.push(
            `PE machine mismatch: expected 0x${expectedMachine.toString(16)}, got 0x${facts.machine.toString(16)}`,
        );
    }
    for (const raw of facts.imports) {
        const name = raw.toLowerCase();
        if (/^api-ms-win-/.test(name)) continue;
        if (PE_ALLOWED_IMPORTS.has(name)) continue;
        errors.push(`PE import not in allowlist: ${raw}`);
    }
    return errors;
}

function runReadelf(args, file) {
    const result = spawnSync('readelf', [...args, '--wide', file], { encoding: 'utf8' });
    if (result.error) {
        throw new Error(
            `readelf is required to inspect ELF artifacts (install binutils): ${result.error.message}`,
        );
    }
    if (result.status !== 0) {
        throw new Error(`readelf ${args.join(' ')} failed: ${(result.stderr || '').trim()}`);
    }
    return result.stdout;
}

/** Verifies one native binary against its platform contract. */
export function verifyNativeFile(file) {
    const { triple, target } = targetFromFilename(file);
    const errors = [];
    const record = { file, triple, target };
    if (!triple) {
        return { ...record, ok: false, errors: [`not a platform-named native addon: ${path.basename(file)}`] };
    }
    if (!target) {
        return { ...record, ok: false, errors: [`unknown native target triple '${triple}'`] };
    }
    const bytes = fs.readFileSync(file);
    record.bytes = bytes.length;
    record.sha256 = createHash('sha256').update(bytes).digest('hex');

    try {
        if (target.startsWith('linux-')) {
            const header = parseElfHeader(runReadelf(['-h'], file));
            const dynamic = parseElfDynamic(runReadelf(['-d'], file));
            const versionInfo = parseElfVersionInfo(runReadelf(['-V'], file));
            const dynSyms = parseElfDynSyms(runReadelf(['--dyn-syms'], file));
            const undefinedSymbols =
                dynSyms.length > 0 ? dynSyms : versionInfo.undefinedSymbols;
            const facts = { ...header, ...dynamic, versionNeeds: versionInfo.versionNeeds, undefinedSymbols };
            parts(record, facts);
            errors.push(...evaluateLinux(facts, target));
            record.needed = facts.needed;
            record.maxGlibc = maxVersion(facts.versionNeeds, 'GLIBC_');
        } else if (target.startsWith('darwin-')) {
            const facts = parseMachO(bytes);
            parts(record, facts);
            errors.push(...evaluateMachO(facts, target));
            record.minos = facts.minos ? facts.minos.join('.') : null;
            record.dylibs = facts.dylibs;
        } else if (target.startsWith('win32-')) {
            const facts = parsePe(bytes);
            parts(record, facts);
            errors.push(...evaluatePe(facts, target));
            record.machine = `0x${facts.machine.toString(16)}`;
            record.imports = facts.imports;
        } else {
            errors.push(`unsupported target ${target}`);
        }
    } catch (error) {
        errors.push(error instanceof Error ? error.message : String(error));
    }
    return { ...record, ok: errors.length === 0, errors };
}

function parts(record, facts) {
    if (facts.machine) record.machine = facts.machine;
    if (facts.elfClass) record.elfClass = facts.elfClass;
}

function maxVersion(versionNeeds, prefix) {
    let best = null;
    for (const need of versionNeeds) {
        for (const version of need.versions) {
            if (!version.startsWith(prefix)) continue;
            const parsed = parseNumericVersion(version);
            if (!parsed) continue;
            if (!best || compareVersion(parsed, best.tuple) > 0) {
                best = { tuple: parsed, name: version };
            }
        }
    }
    return best ? best.name : null;
}

/** Collects `*.node` files from explicit file or directory arguments. */
export function collectNativeFiles(inputs) {
    const files = [];
    const visit = (entry) => {
        if (!fs.existsSync(entry)) return;
        const stat = fs.statSync(entry);
        if (stat.isDirectory()) {
            for (const name of fs.readdirSync(entry)) visit(path.join(entry, name));
        } else if (entry.endsWith('.node')) {
            files.push(path.resolve(entry));
        }
    };
    for (const input of inputs) visit(input);
    return files.sort();
}

function defaultInputs() {
    const flat = path.join(ROOT, 'dist', 'native-flat');
    if (fs.existsSync(flat)) return [flat];
    const packages = path.join(ROOT, 'packages', 'runtimes');
    const dirs = fs.existsSync(packages)
        ? fs
              .readdirSync(packages)
              .filter((name) => /^vmz-(win32|linux|darwin)-/.test(name))
              .map((name) => path.join(packages, name))
        : [];
    return dirs;
}

function main() {
    const args = process.argv.slice(2);
    const json = args.includes('--json');
    const inputs = args.filter((arg) => !arg.startsWith('--'));
    const files = collectNativeFiles(inputs.length > 0 ? inputs : defaultInputs());
    if (files.length === 0) {
        console.error('verify-native-abi: no native addon (.node) found to verify');
        process.exit(1);
    }
    const results = files.map(verifyNativeFile);
    if (json) {
        console.log(JSON.stringify(results, null, 2));
    } else {
        for (const result of results) {
            const status = result.ok ? 'ok' : 'FAIL';
            console.log(
                `[${status}] ${path.basename(result.file)} target=${result.target ?? '?'} sha256=${result.sha256?.slice(0, 12) ?? '?'} bytes=${result.bytes ?? 0}`,
            );
            if (result.target?.startsWith('linux-')) {
                console.log(
                    `       needed=${(result.needed ?? []).join(',')} maxGlibc=${result.maxGlibc ?? 'none'}`,
                );
            } else if (result.target?.startsWith('darwin-')) {
                console.log(`       minos=${result.minos ?? 'none'} dylibs=${(result.dylibs ?? []).join(',')}`);
            } else if (result.target?.startsWith('win32-')) {
                console.log(`       machine=${result.machine} imports=${(result.imports ?? []).join(',')}`);
            }
            for (const error of result.errors) console.log(`       - ${error}`);
        }
    }
    const failed = results.filter((result) => !result.ok);
    if (failed.length > 0) {
        console.error(`verify-native-abi: ${failed.length}/${results.length} native addon(s) violate the contract`);
        process.exit(1);
    }
    console.log(`verify-native-abi: ${results.length} native addon(s) within contract`);
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
    main();
}
