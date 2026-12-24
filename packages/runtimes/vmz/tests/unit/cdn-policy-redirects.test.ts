/**
 * Unit — `_redirects` projection into the local static CDN policy.
 */
import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import test from 'node:test';
import { listenLocalStaticHost, parseHeadersFile, parseRedirectsFile } from '../../dist/workspace/cdn-policy.js';

test('parseRedirectsFile keeps explicit 3xx redirects and skips rewrites/wildcards', () => {
    const redirects = parseRedirectsFile(
        '# comment\n/manager /manager/overview 301\n/chat/:id /chat?id=:id 302!\n/* /index.html 200\n/api/* /api/index.html 200\n',
    );
    assert.deepEqual(
        redirects.map((r) => [r.from, r.to, r.status]),
        [
            ['/manager', '/manager/overview', 301],
            ['/chat/:id', '/chat?id=:id', 302],
        ],
    );
});

test('parseHeadersFile projects indented path headers', () => {
    const headers = parseHeadersFile('/sitemap.xml\n  Content-Type: application/xml\n  X-Robots-Tag: noindex\n# comment\n/robots.txt\n  Cache-Control: max-age=60\n');
    assert.deepEqual(headers, [
        { match: '/sitemap.xml', headers: { 'content-type': 'application/xml', 'x-robots-tag': 'noindex' } },
        { match: '/robots.txt', headers: { 'cache-control': 'max-age=60' } },
    ]);
});

test('local static host applies _redirects and serves HTML with cache headers', async () => {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'vmz-static-redirects-'));
    fs.writeFileSync(path.join(dir, 'index.html'), '<!doctype html><title>ok</title>');
    fs.mkdirSync(path.join(dir, 'manager', 'overview'), { recursive: true });
    fs.writeFileSync(path.join(dir, 'manager', 'overview', 'index.html'), '<!doctype html><title>overview</title>');
    const redirects = parseRedirectsFile(
        '/manager /manager/overview 301\n' +
            '/chat/:id /chat?id=:id 301\n' +
            '/pair/:id/:id2 /dest?second=:id2&first=:id 301\n',
    );
    const server = await listenLocalStaticHost(
        dir,
        {
            redirects,
            headers: [{ match: '**/*.html', headers: { 'cache-control': 'public, max-age=0, must-revalidate' } }],
            errorDocuments: {},
        },
        { port: 0 },
    );
    try {
        const manager = await fetch(`${server.baseUrl}/manager`, { redirect: 'manual' });
        assert.equal(manager.status, 301);
        assert.equal(manager.headers.get('location'), '/manager/overview');
        const chat = await fetch(`${server.baseUrl}/chat/abc%20123`, { redirect: 'manual' });
        assert.equal(chat.status, 301);
        assert.equal(chat.headers.get('location'), '/chat?id=abc%20123');
        const literalPercent = await fetch(`${server.baseUrl}/chat/100%25`, { redirect: 'manual' });
        assert.equal(literalPercent.status, 301);
        assert.equal(literalPercent.headers.get('location'), '/chat?id=100%25');
        const pair = await fetch(`${server.baseUrl}/pair/a/b`, { redirect: 'manual' });
        assert.equal(pair.status, 301);
        assert.equal(pair.headers.get('location'), '/dest?second=b&first=a');
        const page = await fetch(`${server.baseUrl}/manager/overview`);
        assert.equal(page.status, 200);
        assert.equal(page.headers.get('content-type'), 'text/html; charset=utf-8');
        assert.equal(page.headers.get('cache-control'), 'public, max-age=0, must-revalidate');
    } finally {
        await server.close();
        fs.rmSync(dir, { recursive: true, force: true });
    }
});