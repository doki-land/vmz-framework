/**
 * Fixtures for the published Node version policy: boundary matrix and
 * manifest agreement between `bin/node-policy.mjs` and every consumer package.
 */

import assert from 'node:assert/strict';
import { test } from 'node:test';
import { evaluateNodePolicy } from './verify-node-policy.mjs';

test('node policy matrix edges accept the supported range only', () => {
    const result = evaluateNodePolicy();
    assert.deepEqual(result.errors, []);
    assert.equal(result.ok, true);
});
