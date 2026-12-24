/**
 * Unit — stale build artifacts are removed when reusing a dirty dist directory.
 */
import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import test from 'node:test';
import { emitPublicStaticAssets } from '../../dist/workspace/public-static-assets.js';
import { readSiteFaviconHeadHtml, emitSiteFavicon } from '../../dist/workspace/site-favicon.js';

test('emitPublicStaticAssets removes previously copied files deleted from public/', () => {
    const root = fs.mkdtempSync(path.join(os.tmpdir(), 'vmz-public-cleanup-'));
    try {
        const project = path.join(root, 'app');
        const dist = path.join(root, 'dist');
        fs.mkdirSync(path.join(project, 'public', 'nested'), { recursive: true });
        fs.mkdirSync(dist, { recursive: true });
        fs.writeFileSync(path.join(project, 'public', 'nested', 'gone.txt'), 'old');
        fs.writeFileSync(path.join(project, 'public', 'keep.txt'), 'keep');
        emitPublicStaticAssets(dist, { projectRoot: project });
        assert.ok(fs.existsSync(path.join(dist, 'nested', 'gone.txt')));
        fs.rmSync(path.join(project, 'public', 'nested', 'gone.txt'));
        emitPublicStaticAssets(dist, { projectRoot: project });
        assert.equal(fs.existsSync(path.join(dist, 'nested', 'gone.txt')), false);
        assert.equal(fs.existsSync(path.join(dist, 'nested')), false);
        assert.ok(fs.existsSync(path.join(dist, 'keep.txt')));
    } finally {
        fs.rmSync(root, { recursive: true, force: true });
    }
});

test('emitSiteFavicon prefers authored public SVG over stale dist copy', () => {
    const root = fs.mkdtempSync(path.join(os.tmpdir(), 'vmz-favicon-cleanup-'));
    try {
        const project = path.join(root, 'app');
        const dist = path.join(root, 'dist');
        fs.mkdirSync(path.join(project, 'public'), { recursive: true });
        fs.mkdirSync(path.join(dist, 'assets'), { recursive: true });
        fs.writeFileSync(path.join(project, 'public', 'favicon.svg'), '<svg><!-- NEW --></svg>');
        fs.writeFileSync(path.join(dist, 'assets', 'favicon.svg'), '<svg><!-- OLD --></svg>');
        const artifact = emitSiteFavicon(dist, { projectRoot: project, skipNative: true });
        assert.equal(artifact.status, 'ready');
        assert.equal(fs.readFileSync(path.join(dist, 'assets', 'favicon.svg'), 'utf8'), '<svg><!-- NEW --></svg>');
    } finally {
        fs.rmSync(root, { recursive: true, force: true });
    }
});

test('emitSiteFavicon clears previously generated PNG/ICO when source is removed', () => {
    const root = fs.mkdtempSync(path.join(os.tmpdir(), 'vmz-favicon-remove-'));
    try {
        const project = path.join(root, 'app');
        const dist = path.join(root, 'dist');
        fs.mkdirSync(path.join(project, 'public'), { recursive: true });
        fs.mkdirSync(path.join(dist, 'assets'), { recursive: true });
        fs.mkdirSync(path.join(dist, '_vmz'), { recursive: true });
        fs.writeFileSync(path.join(dist, 'assets', 'favicon-16.png'), 'old-png');
        fs.writeFileSync(path.join(dist, 'favicon.ico'), 'old-ico');
        fs.writeFileSync(
            path.join(dist, '_vmz', 'site-favicon.json'),
            JSON.stringify({
                schema: 'vmz.site_favicon.v0',
                status: 'ready',
                ico: 'favicon.ico',
                png: ['assets/favicon-16.png'],
                headHtml: '<link rel="icon" href="/favicon.ico">',
            }),
        );
        const artifact = emitSiteFavicon(dist, { projectRoot: project, skipNative: true });
        assert.equal(artifact.status, 'skipped');
        assert.equal(fs.existsSync(path.join(dist, 'assets', 'favicon-16.png')), false);
        assert.equal(fs.existsSync(path.join(dist, 'favicon.ico')), false);
        assert.equal(readSiteFaviconHeadHtml(dist), '');
    } finally {
        fs.rmSync(root, { recursive: true, force: true });
    }
});