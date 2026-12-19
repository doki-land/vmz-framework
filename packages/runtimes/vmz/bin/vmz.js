#!/usr/bin/env node
import { VMZ_NODE_RANGE, satisfiesVmzNode } from './node-policy.mjs';

if (!satisfiesVmzNode(process.versions.node)) {
    process.stderr.write(
        `vmz: Node ${VMZ_NODE_RANGE} is required (found ${process.versions.node}).\n` +
            '  Pick a supported Node release; TS configs are precompiled to plain ESM, so no TypeScript runtime is needed.\n',
    );
    process.exit(1);
}
const { runCli } = await import('../dist/cli/cli.js');
const code = await runCli(process.argv.slice(2));
// POSIX pipes flush asynchronously, so `process.exit` can drop queued
// diagnostics before CI captures them. Drain both streams first.
await new Promise((resolve) => process.stderr.write('', resolve));
await new Promise((resolve) => process.stdout.write('', resolve));
process.exit(code ?? 0);
