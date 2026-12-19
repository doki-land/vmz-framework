/**
 * Published VMZ Node compatibility range — single source of truth.
 *
 * Plain dependency-free JS on purpose: `bin/vmz.js` evaluates it before loading
 * compiled dist code, and `scripts/ci/verify-node-policy.mjs` checks every
 * publishable manifest's `engines.node` against this constant.
 */

export const VMZ_NODE_RANGE = '^18.20.8 || ^20.19.0 || ^22.14.0 || >=24.12.0';

/** True when `version` (e.g. `20.19.6`) falls inside {@link VMZ_NODE_RANGE}. */
export function satisfiesVmzNode(version) {
    const parts = String(version).replace(/^v/, '').split('.');
    const major = Number.parseInt(parts[0] ?? '', 10);
    const minor = Number.parseInt(parts[1] ?? '', 10);
    const patch = Number.parseInt(parts[2] ?? '', 10);
    if (!Number.isFinite(major) || !Number.isFinite(minor) || !Number.isFinite(patch)) return false;
    if (major === 18) return minor > 20 || (minor === 20 && patch >= 8);
    if (major === 20) return minor >= 19;
    if (major === 22) return minor >= 14;
    if (major >= 24) return major > 24 || minor >= 12;
    return false;
}
