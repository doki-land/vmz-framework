/**
 * A3-cdn: vendor-neutral CDN policy (cache / redirect / error) + local static host.
 * Provider adapters only project the same contract — they must not change RouteId/canonical/CSP.
 */

import crypto from 'node:crypto';
import fs from 'node:fs';
import http from 'node:http';
import path from 'node:path';
import { assertLocaleCacheKey, localeAwareCacheKey } from '../locale/locale-router.js';
import { writePrettyJsonFile } from './pretty-json.js';

export const CDN_POLICY_MANIFEST_SCHEMA = 'vmz.cdn.policy_manifest.v0';
export const CDN_ADAPTER_PROJECTION_SCHEMA = 'vmz.cdn.adapter_projection.v0';

/** HTML: revalidate. Hashed/static assets: long immutable. */
export const CACHE_HTML = 'public, max-age=0, must-revalidate';
export const CACHE_ASSET_IMMUTABLE = 'public, max-age=31536000, immutable';
export const CACHE_META = 'public, max-age=3600';

export interface CdnRedirect {
    from: string;
    to: string;
    status?: number;
    reason?: string;
}

interface BuildCdnPolicyOpts {
    redirects?: CdnRedirect[];
    headers?: Array<{ match: string; headers: Record<string, string> }>;
    localeArtifact?: Record<string, unknown> | null;
}

export interface CdnPolicyManifest {
    schema: string;
    applicationId: unknown;
    deliveryProfile: string;
    origin: string;
    spaFallback: boolean;
    staticManifestDigest: unknown;
    redirects: CdnRedirect[];
    headers: Array<{ match: string; headers: Record<string, string | undefined> }>;
    errorDocuments: unknown[];
    routes: unknown[];
    localeCache: Record<string, unknown>;
    policyDigest?: string;
}

interface EmitCdnPolicyOpts {
    redirects?: CdnRedirect[];
    headers?: Array<{ match: string; headers: Record<string, string> }>;
}

interface LocalStaticHostOpts {
    host?: string;
    port?: number;
}

export interface LocalStaticHost {
    host: string;
    port: number;
    baseUrl: string;
    close: () => Promise<void>;
}

export function buildCdnPolicyManifest(staticManifest: Record<string, unknown>, opts: BuildCdnPolicyOpts = {}) {
    const origin = String(staticManifest.origin || '');
    const localeArt = opts.localeArtifact || null;
    const localeRedirects = buildOmitPrefixRedirects(staticManifest, localeArt);
    const redirects: CdnRedirect[] = [
        { from: '/home', to: '/', status: 301, reason: 'canonical-alias' },
        ...localeRedirects,
        ...(opts.redirects || []),
    ];
    const headers = [
        { match: '**/*.html', headers: { 'cache-control': CACHE_HTML } },
        {
            match: '**/404.html',
            headers: { 'cache-control': CACHE_HTML, 'x-robots-tag': 'noindex, nofollow' },
        },
        // Content-addressed immutable objects (A3 assets/<hash>).
        { match: '**/assets/**', headers: { 'cache-control': CACHE_ASSET_IMMUTABLE } },
        { match: '**/*.{js,css,mjs}', headers: { 'cache-control': CACHE_ASSET_IMMUTABLE } },
        { match: '**/sitemap.xml', headers: { 'cache-control': CACHE_META } },
        { match: '**/robots.txt', headers: { 'cache-control': CACHE_META } },
        ...(opts.headers || []),
    ];
    const errorDocuments = Array.isArray(staticManifest.errorDocuments) ? staticManifest.errorDocuments : [{ status: 404, path: '404.html' }];

    /** @type {any[]} */
    const routes = [];
    /** @type {any[]} */
    const cacheKeyDiagnostics = [];
    const staticRoutes = Array.isArray(staticManifest.routes) ? (staticManifest.routes as any[]) : [];
    for (const r of staticRoutes) {
        const localeId = r.localeId || null;
        const alternates = Array.isArray(r.seo?.alternates) ? r.seo.alternates : [];
        const cacheKey = localeId
            ? localeAwareCacheKey({ routeId: String(r.routeId), localeId: String(localeId), path: String(r.path) })
            : `route=${r.routeId}|path=${r.path}`;
        // When LocaleId is bound, prove the key would still be safe even if Vary: Accept-Language were set.
        if (localeId) {
            const assert = assertLocaleCacheKey({
                cacheKey,
                varyAcceptLanguage: true,
                localeId: String(localeId),
            });
            if (!assert.ok) {
                cacheKeyDiagnostics.push(...(assert.diagnostics || []));
            }
        }
        routes.push({
            routeId: r.routeId,
            path: r.path,
            htmlPath: r.htmlPath,
            canonical: r.seo?.canonical || null,
            localeId,
            cacheKey,
            varyAcceptLanguage: false,
            hreflang: alternates.map((a) => ({
                hreflang: a.hreflang,
                href: a.href,
                localeId: a.localeId || null,
            })),
        });
    }
    if (cacheKeyDiagnostics.length) {
        const msg = cacheKeyDiagnostics.map((d) => d.message || d.code).join('; ');
        throw new Error(`buildCdnPolicyManifest: locale cache key contract failed: ${msg}`);
    }

    const localeRoutes = routes.filter((r) => r.localeId);
    const body: CdnPolicyManifest = {
        schema: CDN_POLICY_MANIFEST_SCHEMA,
        applicationId: staticManifest.applicationId || null,
        deliveryProfile: 'static',
        origin,
        spaFallback: false,
        staticManifestDigest: staticManifest.manifestDigest || null,
        redirects,
        headers,
        errorDocuments,
        routes,
        localeCache: {
            strategy: 'path-locale',
            varyAcceptLanguage: false,
            defaultLocale: localeArt?.defaultLocale || null,
            routeCount: localeRoutes.length,
            locales: [...new Set(localeRoutes.map((r) => r.localeId))],
        },
    };
    body.policyDigest = sha256Hex(canonicalJson(body));
    return body;
}

/**
 * Omit-prefix: /{defaultLocale}/… → canonical unprefixed path (CDN redirect, not Accept-Language).
 * @param {Record<string, any>} staticManifest
 * @param {Record<string, any> | null} localeArt
 */
function buildOmitPrefixRedirects(staticManifest: Record<string, unknown>, localeArt: Record<string, unknown> | null) {
    const routing = (localeArt?.routing || {}) as Record<string, unknown>;
    const defaultLocale = localeArt?.defaultLocale || routing.defaultLocale;
    if (!defaultLocale || routing.defaultPrefix !== 'omit') return [];
    const out: CdnRedirect[] = [];
    const seen = new Set();
    for (const r of (staticManifest.routes || []) as Array<Record<string, unknown>>) {
        if (r.localeId !== defaultLocale) continue;
        const canonical = String(r.path || '/');
        const from = canonical === '/' ? `/${defaultLocale}` : `/${defaultLocale}${canonical.startsWith('/') ? canonical : `/${canonical}`}`;
        if (seen.has(from)) continue;
        seen.add(from);
        out.push({
            from,
            to: canonical,
            status: 301,
            reason: 'locale-omit-prefix-default',
        });
    }
    return out;
}

/**
 * Write CDN policy + adapter projections under dist/_vmz.
 * @param {string} distDir
 * @param {Record<string, any>} staticManifest
 * @param {{ redirects?: Array<{ from: string, to: string, status?: number, reason?: string }> }} [opts]
 */
export function emitCdnPolicy(distDir: string, staticManifest: Record<string, unknown>, opts: EmitCdnPolicyOpts = {}) {
    const localeArtifact = loadLocaleArtifact(distDir);
    const policy = buildCdnPolicyManifest(staticManifest, { ...opts, localeArtifact });
    const vmzDir = path.join(distDir, '_vmz');
    fs.mkdirSync(vmzDir, { recursive: true });
    writePrettyJsonFile(path.join(vmzDir, 'cdn-policy-manifest.json'), policy);

    const local = projectCdnAdapter(policy, 'local-static');
    const netlify = projectCdnAdapter(policy, 'netlify');
    const adaptersDir = path.join(vmzDir, 'adapters');
    fs.mkdirSync(path.join(adaptersDir, 'local-static'), { recursive: true });
    fs.mkdirSync(path.join(adaptersDir, 'netlify'), { recursive: true });
    writePrettyJsonFile(path.join(adaptersDir, 'local-static', 'projection.json'), local);
    writePrettyJsonFile(path.join(adaptersDir, 'netlify', 'projection.json'), netlify);
    fs.writeFileSync(path.join(adaptersDir, 'netlify', '_headers'), String(netlify.files['_headers'] || ''), 'utf8');
    fs.writeFileSync(path.join(adaptersDir, 'netlify', '_redirects'), String(netlify.files['_redirects'] || ''), 'utf8');

    return { policy, adapters: { 'local-static': local, netlify } };
}

/**
 * @param {string} distDir
 */
function loadLocaleArtifact(distDir: string): Record<string, unknown> | null {
    const p = path.join(distDir, '_vmz', 'locale-route-realization.json');
    if (!fs.existsSync(p)) return null;
    try {
        return JSON.parse(fs.readFileSync(p, 'utf8'));
    } catch {
        return null;
    }
}

/**
 * Project vendor-neutral policy to an adapter. Must preserve redirect targets and forbid SPA fallback.
 * @param {Record<string, any>} policy
 * @param {'local-static' | 'netlify'} adapterId
 */
export function projectCdnAdapter(policy: CdnPolicyManifest, adapterId: 'local-static' | 'netlify') {
    if (policy.spaFallback) {
        throw new Error('projectCdnAdapter: spaFallback=true is forbidden');
    }
    if (adapterId === 'local-static') {
        return {
            schema: CDN_ADAPTER_PROJECTION_SCHEMA,
            adapterId: 'local-static',
            policyDigest: policy.policyDigest,
            host: 'vmz-local-static',
            spaFallback: false,
            redirects: policy.redirects,
            headers: policy.headers,
            errorDocuments: policy.errorDocuments,
            files: {},
        };
    }
    if (adapterId === 'netlify') {
        const headerLines = [];
        for (const rule of policy.headers || []) {
            const glob = netlifyGlob(rule.match);
            headerLines.push(glob);
            for (const [k, v] of Object.entries(rule.headers || {})) {
                headerLines.push(`  ${headerCase(k)}: ${v}`);
            }
        }
        const redirectLines = [];
        for (const r of policy.redirects || []) {
            redirectLines.push(`${r.from}  ${r.to}  ${Number(r.status) || 301}`);
        }
        // Explicit only — never `/* /index.html 200`
        const redirectsText = redirectLines.join('\n') + (redirectLines.length ? '\n' : '');
        if (/\*\s+\/index\.html/.test(redirectsText)) {
            throw new Error('netlify adapter refused SPA fallback redirect');
        }
        return {
            schema: CDN_ADAPTER_PROJECTION_SCHEMA,
            adapterId: 'netlify',
            policyDigest: policy.policyDigest,
            host: 'netlify',
            spaFallback: false,
            redirects: policy.redirects,
            headers: policy.headers,
            errorDocuments: policy.errorDocuments,
            files: {
                _headers: headerLines.join('\n') + '\n',
                _redirects: redirectsText,
            },
        };
    }
    throw new Error(`unknown CDN adapter ${adapterId}`);
}

/**
 * Local static host that applies CDNPolicyManifest (redirects, cache headers, 404 doc).
 * @param {string} distDir
 * @param {Record<string, any>} policy
 * @param {{ host?: string, port?: number }} [opts]
 * @returns {Promise<{ host: string, port: number, baseUrl: string, close: () => Promise<void> }>}
 */
export function listenLocalStaticHost(
    distDir: string,
    policy: Record<string, unknown>,
    opts: LocalStaticHostOpts = {},
): Promise<LocalStaticHost> {
    const host = opts.host || '127.0.0.1';
    const port = Number(opts.port || 0);
    const handler = createLocalStaticHandler(distDir, policy);
    const server = http.createServer(handler);
    return new Promise((resolve, reject) => {
        server.listen(port, host, () => {
            const addr = server.address();
            const actualPort = typeof addr === 'object' && addr ? addr.port : port;
            resolve({
                host,
                port: actualPort,
                baseUrl: `http://${host}:${actualPort}`,
                close: () =>
                    new Promise<void>((res, rej) => {
                        server.close((err) => (err ? rej(err) : res(undefined)));
                    }),
            });
        });
        server.on('error', reject);
    });
}

/**
 * @param {string} distDir
 * @param {Record<string, any>} policy
 */
export function createLocalStaticHandler(distDir, policy) {
    const root = path.resolve(distDir);
    return (req, res) => {
        try {
            const url = new URL(req.url || '/', `http://${req.headers.host || '127.0.0.1'}`);
            let pathname = decodeURIComponent(url.pathname || '/');

            const redirectMatch = matchRedirect(policy.redirects || [], pathname);
            if (redirectMatch) {
                const status = Number(redirectMatch.redirect.status) || 301;
                const location = resolveRedirectTarget(redirectMatch.redirect.to, redirectMatch.params);
                const headers = applyHeaderRules(policy.headers || [], pathname, {
                    Location: location,
                });
                res.writeHead(status, headers);
                res.end();
                return;
            }

            let rel = pathname;
            if (rel.endsWith('/')) rel += 'index.html';
            if (rel === '/') rel = '/index.html';
            let file = safeJoin(root, rel.replace(/^\//, ''));
            if (!(file && fs.existsSync(file) && fs.statSync(file).isFile()) && !path.extname(rel)) {
                // Directory-index resolution: the build emits `features/index.html`
                // while `<Link>` renders the extensionless `/features`. Serve both
                // forms so static preview matches the dev host's route matching
                // instead of 404ing the very hrefs the site links to.
                const dirIndex = safeJoin(root, path.posix.join(rel.replace(/^\//, ''), 'index.html'));
                if (dirIndex && fs.existsSync(dirIndex) && fs.statSync(dirIndex).isFile()) file = dirIndex;
            }
            if (file && fs.existsSync(file) && fs.statSync(file).isFile()) {
                const body = fs.readFileSync(file);
                const type = contentType(file);
                const servedRel = `/${path.relative(root, file).split(path.sep).join('/')}`;
                const headers = applyHeaderRules(policy.headers || [], servedRel, {
                    'content-type': type,
                });
                res.writeHead(200, headers);
                res.end(body);
                return;
            }

            const errDoc = (policy.errorDocuments || []).find((e) => Number(e.status) === 404);
            const errPath = errDoc?.path || '404.html';
            const abs404 = path.join(root, errPath);
            if (fs.existsSync(abs404)) {
                const body = fs.readFileSync(abs404);
                const headers = applyHeaderRules(policy.headers || [], `/${errPath}`, {
                    'content-type': 'text/html; charset=utf-8',
                });
                res.writeHead(404, headers);
                res.end(body);
                return;
            }
            res.writeHead(404, { 'content-type': 'text/plain; charset=utf-8' });
            res.end('not found');
        } catch (err) {
            res.writeHead(500, { 'content-type': 'text/plain; charset=utf-8' });
            res.end(err instanceof Error ? err.message : String(err));
        }
    };
}

/**
 * Parse a Netlify/Cloudflare-style `_redirects` file into policy redirects.
 * Only explicit 3xx redirects (exact or `:param` segments) are projected into
 * the CDN policy; wildcard/rewrite rules are left for the deployment host.
 * @param {string} text
 * @returns {CdnRedirect[]}
 */
export function parseRedirectsFile(text: string): CdnRedirect[] {
    const out: CdnRedirect[] = [];
    for (const rawLine of String(text || '').replace(/^\uFEFF/, '').split(/\r?\n/)) {
        const line = rawLine.trim();
        if (!line || line.startsWith('#')) continue;
        const fields = line.split(/\s+/).filter(Boolean);
        if (fields.length < 2) continue;
        const [from, to] = fields;
        if (!from.startsWith('/') || !to) continue;
        if (from.includes('*') || to.includes('*') || from.includes(':splat') || to.includes(':splat')) continue;
        let status = 301;
        const statusField = fields.slice(2).find((field) => /^\d{3}!?$/.test(field));
        if (statusField) status = Number(statusField.replace(/!$/, ''));
        if (status < 300 || status > 399) continue;
        out.push({ from, to, status, reason: 'public/_redirects' });
    }
    return out;
}

/**
 * Parse a Netlify/Cloudflare-style `_headers` file into header rules.
 * @param {string} text
 * @returns {Array<{ match: string, headers: Record<string, string> }>}
 */
export function parseHeadersFile(text: string): Array<{ match: string; headers: Record<string, string> }> {
    const out: Array<{ match: string; headers: Record<string, string> }> = [];
    let current: { match: string; headers: Record<string, string> } | null = null;
    for (const rawLine of String(text || '').replace(/^\uFEFF/, '').split(/\r?\n/)) {
        if (!rawLine.trim() || rawLine.trim().startsWith('#')) continue;
        if (!/^\s/.test(rawLine)) {
            const match = rawLine.trim();
            current = match.startsWith('/') ? { match, headers: {} } : null;
            if (current) out.push(current);
            continue;
        }
        if (!current) continue;
        const idx = rawLine.indexOf(':');
        if (idx <= 0) continue;
        const key = rawLine.slice(0, idx).trim().toLowerCase();
        const value = rawLine.slice(idx + 1).trim();
        if (key && value) current.headers[key] = value;
    }
    return out.filter((rule) => Object.keys(rule.headers).length > 0);
}

/**
 * @param {Array<{ from: string, to: string, status?: number }>} redirects
 * @param {string} pathname
 */
function matchRedirect(redirects, pathname) {
    const p = pathname.replace(/\/+$/, '') || '/';
    for (const r of redirects) {
        const params = matchRedirectPattern(String(r.from || ''), p);
        if (params) return { redirect: r, params };
    }
    return null;
}

/**
 * Match an exact path or a `:param` segment pattern and capture its values.
 * @param {string} pattern
 * @param {string} pathname
 * @returns {Record<string, string> | null}
 */
function matchRedirectPattern(pattern, pathname) {
    const from = pattern.replace(/\/+$/, '') || '/';
    if (!from.includes(':')) return from === pathname ? {} : null;
    const fromSegments = from.split('/').filter(Boolean);
    const pathSegments = pathname.split('/').filter(Boolean);
    if (fromSegments.length !== pathSegments.length) return null;
    const params: Record<string, string> = {};
    for (let i = 0; i < fromSegments.length; i += 1) {
        const segment = fromSegments[i];
        if (segment.startsWith(':')) {
            // `pathname` is already decoded once by the request handler; decoding a
            // segment again breaks literal `%` values (e.g. `/chat/100%25`).
            params[segment.slice(1)] = pathSegments[i];
        } else if (segment !== pathSegments[i]) {
            return null;
        }
    }
    return params;
}

/**
 * Substitute captured `:param` values into a redirect target.
 * @param {string} target
 * @param {Record<string, string>} params
 */
export function resolveRedirectTarget(target: string, params: Record<string, string>): string {
    // Replace whole parameter tokens only: sequential `replaceAll(':id')` corrupts
    // longer names such as `:id2` when both appear in the same target.
    return String(target || '').replace(/:([A-Za-z_][A-Za-z0-9_]*)/g, (token, key: string) => {
        if (!Object.hasOwn(params, key)) return token;
        return encodeURIComponent(String(params[key]));
    });
}

/**
 * @param {Array<{ match: string, headers: Record<string, string> }>} rules
 * @param {string} pathname
 * @param {Record<string, string>} base
 */
function applyHeaderRules(rules, pathname, base = {}) {
    /** @type {Record<string, string>} */
    const out = { ...base };
    for (const rule of rules) {
        if (matchGlob(rule.match, pathname)) {
            Object.assign(out, rule.headers || {});
        }
    }
    return out;
}

/**
 * Minimal glob matcher for CDN header rules (html / js|css|mjs / exact / prefix).
 * @param {string} pattern
 * @param {string} pathname
 */
export function matchGlob(pattern, pathname) {
    const p = pathname.startsWith('/') ? pathname : `/${pathname}`;
    const pat = String(pattern || '');
    if (pat === '**/*.html') return p.endsWith('.html');
    if (pat === '**/404.html') return p === '/404.html' || p.endsWith('/404.html');
    if (pat === '**/assets/**') return p === '/assets' || p.startsWith('/assets/');
    if (pat === '**/*.{js,css,mjs}') return /\.(js|css|mjs)$/.test(p);
    if (pat === '**/sitemap.xml') return p.endsWith('/sitemap.xml') || p === '/sitemap.xml';
    if (pat === '**/robots.txt') return p.endsWith('/robots.txt') || p === '/robots.txt';
    if (pat.endsWith('/**')) {
        const prefix = pat.slice(0, -3);
        // Only treat as path prefix when pattern is absolute-ish (starts with / or bare segment).
        if (prefix.startsWith('/')) {
            return p === prefix || p.startsWith(prefix + '/');
        }
        if (!prefix.includes('*')) {
            return p === `/${prefix}` || p.startsWith(`/${prefix}/`);
        }
    }
    return p === pat || p === `/${pat.replace(/^\//, '')}`;
}

function netlifyGlob(match) {
    if (match === '**/*.html') return '/*.html';
    if (match === '**/404.html') return '/404.html';
    if (match === '**/assets/**') return '/assets/*';
    if (match === '**/*.{js,css,mjs}') return '/*.{js,css,mjs}';
    if (match === '**/sitemap.xml') return '/sitemap.xml';
    if (match === '**/robots.txt') return '/robots.txt';
    return match.startsWith('/') ? match : `/${match}`;
}

function headerCase(name) {
    return String(name)
        .split('-')
        .map((p) => p.charAt(0).toUpperCase() + p.slice(1))
        .join('-');
}

const CONTENT_TYPES: Record<string, string> = {
    '.html': 'text/html; charset=utf-8',
    '.js': 'text/javascript; charset=utf-8',
    '.mjs': 'text/javascript; charset=utf-8',
    '.css': 'text/css; charset=utf-8',
    '.json': 'application/json; charset=utf-8',
    '.map': 'application/json; charset=utf-8',
    '.webmanifest': 'application/manifest+json; charset=utf-8',
    '.wasm': 'application/wasm',
    '.woff2': 'font/woff2',
    '.woff': 'font/woff',
    '.otf': 'font/otf',
    '.ttf': 'font/ttf',
    '.svg': 'image/svg+xml',
    '.png': 'image/png',
    '.jpg': 'image/jpeg',
    '.jpeg': 'image/jpeg',
    '.gif': 'image/gif',
    '.webp': 'image/webp',
    '.avif': 'image/avif',
    '.ico': 'image/x-icon',
    '.xml': 'application/xml; charset=utf-8',
    '.txt': 'text/plain; charset=utf-8',
    '.csv': 'text/csv; charset=utf-8',
    '.pdf': 'application/pdf',
    '.mp3': 'audio/mpeg',
    '.wav': 'audio/wav',
    '.ogg': 'audio/ogg',
    '.mp4': 'video/mp4',
    '.webm': 'video/webm',
    '.zip': 'application/zip',
};

function contentType(file) {
    return CONTENT_TYPES[path.extname(file).toLowerCase()] || 'application/octet-stream';
}

/**
 * @param {string} root
 * @param {string} rel
 */
function safeJoin(root, rel) {
    const full = path.resolve(root, rel);
    const normRoot = path.resolve(root);
    if (full !== normRoot && !full.startsWith(normRoot + path.sep)) return null;
    return full;
}

function sha256Hex(data) {
    return crypto.createHash('sha256').update(data).digest('hex');
}

function canonicalJson(value) {
    return JSON.stringify(sortKeys(value));
}

function sortKeys(value) {
    if (Array.isArray(value)) return value.map(sortKeys);
    if (value && typeof value === 'object') {
        const out = {};
        for (const k of Object.keys(value).sort()) out[k] = sortKeys(value[k]);
        return out;
    }
    return value;
}
