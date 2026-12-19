/**
 * Consumer Node version policy gate.
 *
 * Verifies that every publishable package consumed by the VMZ CLI (runtime,
 * official plugins, adapters) declares the single `VMZ_NODE_RANGE` from
 * `bin/node-policy.mjs`, and that the CLI gate accepts/rejects the matrix edges.
 *
 * Usage:
 *   node scripts/ci/verify-node-policy.mjs
 */

import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { VMZ_NODE_RANGE, satisfiesVmzNode } from '../../packages/runtimes/vmz/bin/node-policy.mjs';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..');

/** Manifests that ship user-consumed runtime code. */
export const POLICY_PACKAGE_DIRS = [
    'packages/runtimes/vmz',
    'packages/runtimes/vmz-runtime',
    'packages/runtimes/vmz-commander',
    'packages/runtimes/vmz-diagnostic',
    'packages/runtimes/vmz-protocol',
    'packages/runtimes/vmz-test',
    'packages/plugins/vmz-plugin',
    'packages/plugins/vmz-plugin-shiki',
    'packages/plugins/vmz-plugin-mermaid',
    'packages/plugins/vmz-plugin-monaco',
    'packages/plugins/vmz-plugin-markdown-it',
    'packages/plugins/vmz-plugin-mathjax',
    'packages/plugins/vmz-plugin-echarts',
    'packages/plugins/vmz-plugin-iconify',
    'packages/plugins/vmz-plugin-katex',
    'packages/plugins/vmz-plugin-codemirror',
];

/** Edge values of the published support matrix. */
export const MATRIX = {
    accepted: ['18.20.8', '18.21.0', '20.19.0', '20.19.6', '22.14.0', '22.18.0', '22.99.0', '24.12.0', '24.18.0', '25.0.0'],
    rejected: ['16.20.0', '17.9.0', '18.19.1', '18.20.7', '19.1.0', '20.18.3', '21.7.0', '22.13.1', '23.11.0', '24.11.2'],
};

export function evaluateNodePolicy(root = ROOT) {
    const errors = [];
    for (const version of MATRIX.accepted) {
        if (!satisfiesVmzNode(version)) errors.push(`node-policy rejects supported version ${version}`);
    }
    for (const version of MATRIX.rejected) {
        if (satisfiesVmzNode(version)) errors.push(`node-policy accepts unsupported version ${version}`);
    }
    for (const dir of POLICY_PACKAGE_DIRS) {
        const manifestPath = path.join(root, dir, 'package.json');
        if (!fs.existsSync(manifestPath)) {
            errors.push(`missing policy package manifest: ${dir}/package.json`);
            continue;
        }
        const manifest = JSON.parse(fs.readFileSync(manifestPath, 'utf8'));
        const actual = manifest.engines?.node;
        if (actual !== VMZ_NODE_RANGE) {
            errors.push(`${manifest.name ?? dir}: engines.node is '${actual ?? '<missing>'}', expected '${VMZ_NODE_RANGE}'`);
        }
    }
    return { ok: errors.length === 0, errors };
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
    const result = evaluateNodePolicy();
    if (!result.ok) {
        for (const error of result.errors) console.error(`verify-node-policy: ${error}`);
        process.exit(1);
    }
    console.log(`verify-node-policy: ${POLICY_PACKAGE_DIRS.length} manifests declare '${VMZ_NODE_RANGE}'`);
}
