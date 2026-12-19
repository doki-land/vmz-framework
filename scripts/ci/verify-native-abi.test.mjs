/**
 * Fixtures for the native ABI contract gate. The 0.3.17 Linux artifact failed
 * on glibc 2.35 because libm.so.6 required GLIBC_2.43, so the gate must reject
 * that exact evidence while passing a glibc-2.28-compatible binary.
 */

import assert from 'node:assert/strict';
import { test } from 'node:test';

import {
    GLIBC_MAX,
    checkElfVersion,
    compareVersion,
    evaluateLinux,
    evaluateMachO,
    evaluatePe,
    parseElfDynSyms,
    parseElfDynamic,
    parseElfHeader,
    parseElfVersionInfo,
    parseMachO,
    parseNumericVersion,
    parsePe,
    targetFromFilename,
} from './verify-native-abi.mjs';

const ELF_HEADER_X64 = `
  Class:                             ELF64
  Data:                              2's complement, little endian
  Type:                              DYN (Shared object file)
  Machine:                           Advanced Micro Devices X86-64
`;

const ELF_HEADER_ARM64 = ELF_HEADER_X64.replace('Advanced Micro Devices X86-64', 'AArch64');

const ELF_DYNAMIC = `
 0x0000000000000001 (NEEDED)             Shared library: [libc.so.6]
 0x0000000000000001 (NEEDED)             Shared library: [libm.so.6]
 0x0000000000000001 (NEEDED)             Shared library: [libgcc_s.so.1]
`;

const ELF_VERSIONS_BAD = `
Version definition section '.gnu.version_d' contains 1 entry:
  Addr: 0x0000000000000000  Offset: 0x00000000000032b0  Link: 5 (.dynstr)

    000000: Rev: 1  Flags: BASE  Index: 1  Cnt: 1  Name: GLIBC_2.2.5

Version needs section '.gnu.version_r' contains 2 entries:
 Addr: 0x0000000000000000  Offset: 0x00000000000032e0  Link: 5 (.dynstr)

  000000: Version: 1  File: libm.so.6  Cnt: 2
  0x0010:   Name: GLIBC_2.43  Flags: none  Version: 2
  0x0020:   Name: GLIBC_2.2.5  Flags: none  Version: 1

  000040: Version: 1  File: libc.so.6  Cnt: 1
  0x0050:   Name: GLIBC_2.39  Flags: none  Version: 3
`;

const ELF_VERSIONS_GOOD = `
Version needs section '.gnu.version_r' contains 2 entries:
 Addr: 0x0000000000000000  Offset: 0x00000000000032e0  Link: 5 (.dynstr)

  000000: Version: 1  File: libc.so.6  Cnt: 2
  0x0010:   Name: GLIBC_2.28  Flags: none  Version: 2
  0x0020:   Name: GLIBC_2.14  Flags: none  Version: 1

  000040: Version: 1  File: libgcc_s.so.1  Cnt: 1
  0x0050:   Name: GCC_3.0  Flags: none  Version: 3
`;

const ELF_DYNSYMS_BAD = `
Symbol table '.dynsym' contains 2 entries:
   Num:    Value          Size Type    Bind   Vis      Ndx Name
     1: 0000000000000000     0 FUNC    GLOBAL DEFAULT  UND atan2f@GLIBC_2.43 (2)
     2: 0000000000000000     0 FUNC    GLOBAL DEFAULT  UND acosf@GLIBC_2.43 (2)
`;

const ELF_DYNSYMS_GOOD = `
Symbol table '.dynsym' contains 2 entries:
   Num:    Value          Size Type    Bind   Vis      Ndx Name
     1: 0000000000000000     0 FUNC    GLOBAL DEFAULT  UND atan2f@GLIBC_2.2.5 (3)
     2: 0000000000000000     0 FUNC    GLOBAL DEFAULT  UND __libc_start_main@GLIBC_2.2.5 (2)
`;

test('numeric versions compare as tuples', () => {
    assert.deepEqual(parseNumericVersion('GLIBC_2.28'), [2, 28, 0]);
    assert.equal(compareVersion([2, 28, 0], GLIBC_MAX), 0);
    assert.equal(compareVersion([2, 43, 0], GLIBC_MAX), 1);
    assert.equal(compareVersion([2, 14, 0], [2, 28, 0]), -1);
    assert.equal(compareVersion([10, 15, 0], [11, 0, 0]), -1);
});

test('target triple comes from the platform-named file', () => {
    assert.deepEqual(targetFromFilename('/x/vmz.linux-x64-gnu.node'), {
        triple: 'linux-x64-gnu',
        target: 'linux-x64',
    });
    assert.equal(targetFromFilename('/x/vmz.darwin-arm64.node').target, 'darwin-arm64');
    assert.equal(targetFromFilename('/x/vmz.win32-arm64-msvc.node').target, 'win32-arm64');
    assert.equal(targetFromFilename('/x/vmz.node').target, null);
});

test('the glibc 2.43 failure names library, version and calling symbols', () => {
    const header = parseElfHeader(ELF_HEADER_X64);
    const dynamic = parseElfDynamic(ELF_DYNAMIC);
    const versionInfo = parseElfVersionInfo(ELF_VERSIONS_BAD);
    const undefinedSymbols = parseElfDynSyms(ELF_DYNSYMS_BAD);
    const errors = evaluateLinux(
        { ...header, ...dynamic, versionNeeds: versionInfo.versionNeeds, undefinedSymbols },
        'linux-x64',
    );
    assert.equal(versionInfo.versionNeeds.length, 2);
    const glibc43 = errors.find((error) => error.includes('GLIBC_2.43'));
    assert.ok(glibc43, JSON.stringify(errors));
    assert.match(glibc43, /libm\.so\.6/);
    assert.match(glibc43, /atan2f, acosf/);
    assert.ok(errors.some((error) => error.includes('GLIBC_2.39')));
});

test('a glibc 2.28-compatible ELF passes for both architectures', () => {
    const facts = (header) => ({
        ...parseElfHeader(header),
        ...parseElfDynamic(ELF_DYNAMIC),
        ...parseElfVersionInfo(ELF_VERSIONS_GOOD),
        undefinedSymbols: parseElfDynSyms(ELF_DYNSYMS_GOOD),
    });
    assert.deepEqual(evaluateLinux(facts(ELF_HEADER_X64), 'linux-x64'), []);
    assert.deepEqual(evaluateLinux(facts(ELF_HEADER_ARM64), 'linux-arm64'), []);
    const wrongArch = evaluateLinux(facts(ELF_HEADER_X64), 'linux-arm64');
    assert.ok(wrongArch.some((error) => error.includes('machine mismatch')));
});

test('ELF contract rejects stray libraries, rpath and private versions', () => {
    const facts = {
        ...parseElfHeader(ELF_HEADER_X64),
        needed: ['libc.so.6', 'libstdc++.so.6'],
        rpath: ['$ORIGIN/../lib'],
        runpath: [],
        versionNeeds: [{ file: 'libc.so.6', versions: ['GLIBC_PRIVATE', 'GLIBCXX_3.4.30'] }],
        undefinedSymbols: [],
    };
    const errors = evaluateLinux(facts, 'linux-x64');
    assert.ok(errors.some((error) => error.includes('libstdc++.so.6')));
    assert.ok(errors.some((error) => error.includes('RPATH')));
    assert.ok(errors.some((error) => error.includes('GLIBC_PRIVATE')));
    assert.ok(errors.some((error) => error.includes('GLIBCXX_3.4.30')));
    assert.equal(checkElfVersion('libc.so.6', 'GLIBC_2.28'), null);
    assert.notEqual(checkElfVersion('libc.so.6', 'GLIBC_2.29'), null);
});

function machoFixture({ cputype = 0x0100000c, minos = [11, 0, 0], dylibs = ['/usr/lib/libSystem.B.dylib'] } = {}) {
    const commands = [];
    const build = Buffer.alloc(24);
    build.writeUInt32LE(0x32, 0);
    build.writeUInt32LE(24, 4);
    build.writeUInt32LE(1, 8);
    build.writeUInt32LE((minos[0] << 16) | (minos[1] << 8) | minos[2], 12);
    build.writeUInt32LE(0, 16);
    build.writeUInt32LE(0, 20);
    commands.push(build);
    for (const dylib of dylibs) {
        const name = Buffer.from(`${dylib}\0`, 'latin1');
        const size = Math.ceil((24 + name.length) / 8) * 8;
        const cmd = Buffer.alloc(size);
        cmd.writeUInt32LE(0x0c, 0);
        cmd.writeUInt32LE(size, 4);
        cmd.writeUInt32LE(24, 8);
        cmd.writeUInt32LE(0, 12);
        cmd.writeUInt32LE(0, 16);
        cmd.writeUInt32LE(0, 20);
        name.copy(cmd, 24);
        commands.push(cmd);
    }
    const header = Buffer.alloc(32);
    header.writeUInt32LE(0xfeedfacf, 0);
    header.writeUInt32LE(cputype, 4);
    header.writeUInt32LE(0, 8);
    header.writeUInt32LE(6, 12);
    header.writeUInt32LE(commands.length, 16);
    header.writeUInt32LE(commands.reduce((sum, cmd) => sum + cmd.length, 0), 20);
    return Buffer.concat([header, ...commands]);
}

test('Mach-O contract checks deployment target, cpu and dylibs', () => {
    const good = parseMachO(machoFixture());
    assert.deepEqual(evaluateMachO(good, 'darwin-arm64'), []);

    const lowerTarget = parseMachO(machoFixture({ minos: [10, 15, 0] }));
    assert.deepEqual(evaluateMachO(lowerTarget, 'darwin-arm64'), []);

    const tooNew = parseMachO(machoFixture({ minos: [12, 0, 0] }));
    assert.ok(evaluateMachO(tooNew, 'darwin-arm64').some((error) => error.includes('12.0.0')));

    const x64 = parseMachO(machoFixture({ cputype: 0x01000007, minos: [10, 15, 0] }));
    assert.deepEqual(evaluateMachO(x64, 'darwin-x64'), []);

    const stray = parseMachO(machoFixture({ dylibs: ['/usr/lib/libSystem.B.dylib', '/opt/homebrew/lib/libfoo.dylib'] }));
    assert.ok(evaluateMachO(stray, 'darwin-arm64').some((error) => error.includes('libfoo.dylib')));
});

function peFixture({ machine = 0x8664, imports = ['KERNEL32.dll', 'api-ms-win-crt-runtime-l1-1-0.dll'] } = {}) {
    const bytes = Buffer.alloc(0x400);
    bytes.write('MZ', 0, 'latin1');
    bytes.writeUInt32LE(0x40, 0x3c);
    bytes.write('PE\0\0', 0x40, 'latin1');
    bytes.writeUInt16LE(machine, 0x44);
    bytes.writeUInt16LE(1, 0x46);
    bytes.writeUInt16LE(0xf0, 0x54);
    const optional = 0x58;
    bytes.writeUInt16LE(0x20b, optional);
    bytes.writeUInt32LE(0x1000, optional + 112 + 8);
    bytes.writeUInt32LE(0x40, optional + 112 + 12);
    const sectionTable = optional + 0xf0;
    bytes.writeUInt32LE(0x1000, sectionTable + 12);
    bytes.writeUInt32LE(0x200, sectionTable + 16);
    bytes.writeUInt32LE(0x200, sectionTable + 20);
    let nameCursor = 0x280;
    let descriptor = 0x200;
    for (const dll of imports) {
        const nameRva = 0x1000 + (nameCursor - 0x200);
        bytes.writeUInt32LE(nameRva, descriptor + 12);
        descriptor += 20;
        bytes.write(`${dll}\0`, nameCursor, 'latin1');
        nameCursor += dll.length + 1;
    }
    return bytes;
}

test('PE contract checks machine and import allowlist', () => {
    const good = parsePe(peFixture());
    assert.equal(good.machine, 0x8664);
    assert.deepEqual(good.imports, ['KERNEL32.dll', 'api-ms-win-crt-runtime-l1-1-0.dll']);
    assert.deepEqual(evaluatePe(good, 'win32-x64'), []);

    const stray = parsePe(peFixture({ imports: ['KERNEL32.dll', 'sqlite3.dll'] }));
    assert.ok(evaluatePe(stray, 'win32-x64').some((error) => error.includes('sqlite3.dll')));

    const wrongArch = evaluatePe(good, 'win32-arm64');
    assert.ok(wrongArch.some((error) => error.includes('machine mismatch')));
});
