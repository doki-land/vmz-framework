/**
 * Minimal in-tree CDP transport + system Chrome smoke for CI.
 * Usage: CHROME_PATH=/path/to/chrome node scripts/chrome-smoke.mjs
 */
import { spawn } from 'node:child_process';
import fs from 'node:fs';
import http from 'node:http';
import net from 'node:net';
import os from 'node:os';
import path from 'node:path';
import { connect, launch } from '../dist/browser-cdp.js';

const chrome = process.env.CHROME_PATH || process.env.VMZ_BROWSER || process.env.PUPPETEER_EXECUTABLE_PATH;
if (!chrome) {
    console.error('chrome-smoke: set CHROME_PATH');
    process.exit(2);
}

const puppeteer = { launch, connect };

const baseArgs = [
    '--no-sandbox',
    '--disable-setuid-sandbox',
    '--disable-dev-shm-usage',
    '--disable-gpu',
    '--disable-software-rasterizer',
    '--font-render-hinting=none',
    '--mute-audio',
    '--disable-extensions',
    '--disable-background-networking',
    '--disable-default-apps',
    '--disable-sync',
    '--no-first-run',
    '--metrics-recording-only',
];

function sleep(ms) {
    return new Promise((r) => setTimeout(r, ms));
}

function waitPort(port, ms = 20_000) {
    const start = Date.now();
    return new Promise((resolve, reject) => {
        const tick = () => {
            const socket = net.connect({ port, host: '127.0.0.1' }, () => {
                socket.end();
                resolve();
            });
            socket.on('error', () => {
                if (Date.now() - start > ms) reject(new Error(`port ${port} not open within ${ms}ms`));
                else setTimeout(tick, 100);
            });
        };
        tick();
    });
}

async function startFixtureServer() {
    const pages = {
        '/page1': `<!DOCTYPE html><h1 id="ok">ok</h1>
<input id="name">
<select id="pick"><option value="a">a</option><option value="b">b</option></select>
<input id="file" type="file">
<button id="btn">go</button>
<div id="out"></div>
<div id="filename"></div>
<script>
document.getElementById('pick').addEventListener('change', (event) => {
    window.__changed = event.target.value;
});
document.getElementById('file').addEventListener('change', (event) => {
    document.getElementById('filename').textContent = event.target.files[0]?.name || '';
});
document.getElementById('btn').addEventListener('click', () => {
    document.getElementById('out').textContent =
        document.getElementById('name').value + ':' + document.getElementById('pick').value;
});
document.addEventListener('touchstart', () => { window.__touched = true; }, { passive: true });
</script>`,
        '/page2': '<!DOCTYPE html><h1 id="page2">two</h1>',
    };
    const server = http.createServer((request, response) => {
        const pathname = new URL(request.url || '/', 'http://127.0.0.1').pathname;
        const body = pages[pathname];
        if (!body) {
            response.writeHead(404);
            response.end('not found');
            return;
        }
        response.writeHead(200, { 'content-type': 'text/html; charset=utf-8' });
        response.end(body);
    });
    await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
    const port = server.address().port;
    return { baseUrl: `http://127.0.0.1:${port}`, close: () => new Promise((resolve) => server.close(resolve)) };
}

function assertSmoke(condition, message) {
    if (!condition) throw new Error(`chrome-smoke assertion failed: ${message}`);
}

async function exercise(browser, label) {
    const version = await browser.version();
    await sleep(200);
    const fixture = await startFixtureServer();
    const page = await browser.newPage();
    page.setDefaultTimeout(20_000);
    try {
        await page.setContent('<!DOCTYPE html><h1 id="ok">ok</h1>', { waitUntil: 'domcontentloaded' });
        const text = await page.$eval('#ok', (el) => el.textContent);
        assertSmoke(text === 'ok', `setContent text: ${text}`);

        await page.setViewport({ width: 640, height: 480, deviceScaleFactor: 1 });
        const viewport = page.viewport();
        const innerWidth = await page.evaluate(() => window.innerWidth);
        assertSmoke(viewport.width === 640 && innerWidth === 640, `viewport width: ${viewport.width}/${innerWidth}`);

        await page.emulateMediaFeatures([{ name: 'prefers-color-scheme', value: 'dark' }]);
        const dark = await page.evaluate(() => window.matchMedia('(prefers-color-scheme: dark)').matches);
        assertSmoke(dark === true, 'prefers-color-scheme dark');

        await page.evaluateOnNewDocument(() => {
            window.__injected = 'yes';
        });
        const responses = [];
        page.on('response', (response) => {
            responses.push({ url: response.url(), status: response.status() });
        });
        await page.goto(`${fixture.baseUrl}/page1`, { waitUntil: 'load' });
        await page.waitForSelector('#name');
        assertSmoke(
            await page.evaluate(() => window.__injected === 'yes'),
            'evaluateOnNewDocument injection',
        );
        assertSmoke(
            responses.some((entry) => entry.url.endsWith('/page1') && entry.status === 200),
            `response event: ${JSON.stringify(responses)}`,
        );

        await page.focus('#name');
        await page.keyboard.type('a');
        await page.click('#name');
        await page.keyboard.type('bc');
        assertSmoke((await page.$eval('#name', (el) => el.value)) === 'abc', 'keyboard typing');

        const selected = await page.select('#pick', 'b');
        assertSmoke(selected.length === 1 && selected[0] === 'b', `select returned: ${JSON.stringify(selected)}`);
        assertSmoke((await page.evaluate(() => window.__changed)) === 'b', 'select change event');

        const fileInput = await page.$('#file');
        assertSmoke(Boolean(fileInput), 'element handle query');
        const uploadDir = fs.mkdtempSync(path.join(os.tmpdir(), 'vmz-upload-'));
        const uploadPath = path.join(uploadDir, 'sample.txt');
        fs.writeFileSync(uploadPath, 'upload smoke');
        try {
            await fileInput.uploadFile(uploadPath);
            await page.waitForFunction(
                () => document.getElementById('filename')?.textContent === 'sample.txt',
                { timeout: 5000 },
            );
        } finally {
            try {
                fs.rmSync(uploadDir, { recursive: true, force: true, maxRetries: 5, retryDelay: 100 });
            } catch {
                /* Chrome may still hold the file briefly on Windows; the temp dir is disposable */
            }
        }
        assertSmoke(!(await page.$('#missing')), 'missing element handle query');

        const rect = await page.$eval('#btn', (el) => {
            const box = el.getBoundingClientRect();
            return { x: box.left + box.width / 2, y: box.top + box.height / 2 };
        });
        await page.mouse.click(rect.x, rect.y);
        const output = await page.$eval('#out', (el) => el.textContent);
        assertSmoke(output === 'abc:b', `mouse click output: ${output}`);

        await page.setViewport({ width: 640, height: 480, hasTouch: true });
        await page.touchscreen.tap(rect.x, rect.y);
        await sleep(50);
        assertSmoke(await page.evaluate(() => window.__touched === true), 'touchscreen tap');
        await page.setViewport({ width: 640, height: 480, hasTouch: false });
        assertSmoke(page.viewport().hasTouch === false, 'touch disable');

        await page.goto(`${fixture.baseUrl}/page2`, { waitUntil: 'load' });
        await page.waitForSelector('#page2');
        await page.goBack({ waitUntil: 'load' });
        await page.waitForSelector('#name');
        console.log(`chrome smoke ok (${label}) version=${version} text=${text} facade=viewport,media,input,touch,history,response`);
    } finally {
        await page.close().catch(() => {});
        await fixture.close();
    }
}

function gha(kind, message) {
    if (process.env.GITHUB_ACTIONS === 'true') {
        console.log(`::${kind} title=chrome-smoke::${String(message).replace(/[\r\n]+/g, ' ')}`);
    }
}

async function tryConnectRemote(label, extraArgs = []) {
    console.log(`chrome-smoke: trying ${label}`);
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'vmz-chrome-'));
    const port = 9200 + Math.floor(Math.random() * 700);
    const args = [...baseArgs, ...extraArgs, `--remote-debugging-port=${port}`, `--user-data-dir=${dir}`, 'about:blank'];
    let stderr = '';
    const child = spawn(chrome, args, {
        stdio: ['ignore', 'pipe', 'pipe'],
        env: { ...process.env, HOME: dir },
    });
    child.stderr.on('data', (b) => {
        stderr += String(b);
    });
    child.stdout.on('data', () => {});
    let exitCode = null;
    child.on('exit', (code) => {
        exitCode = code;
    });
    try {
        await waitPort(port);
        const browser = await puppeteer.connect({
            browserURL: `http://127.0.0.1:${port}`,
            protocolTimeout: 60_000,
        });
        try {
            await exercise(browser, label);
        } finally {
            try {
                await browser.disconnect();
            } catch {
                /* ignore */
            }
        }
    } finally {
        try {
            child.kill('SIGKILL');
        } catch {
            /* ignore */
        }
        await sleep(50);
        try {
            fs.rmSync(dir, { recursive: true, force: true, maxRetries: 5, retryDelay: 100 });
        } catch {
            /* Chrome may still hold a profile file on Windows; the temp dir is disposable */
        }
        if (exitCode != null && exitCode !== 0) {
            console.error(`chrome-smoke: ${label} chrome exit=${exitCode}`);
        }
        if (stderr.trim()) {
            console.error(`chrome-smoke: ${label} chrome stderr:\n${stderr.slice(-2500)}`);
        }
    }
}

async function tryLaunch(label, opts) {
    console.log(`chrome-smoke: trying ${label}`);
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'vmz-chrome-'));
    const browser = await puppeteer.launch({
        executablePath: chrome,
        headless: true,
        protocolTimeout: 60_000,
        dumpio: process.env.VMZ_BROWSER_DEBUG === '1',
        ...opts,
        args: [...(opts.args || []), `--user-data-dir=${dir}`],
    });
    try {
        await exercise(browser, label);
    } finally {
        await browser.close().catch(() => {});
        try {
            fs.rmSync(dir, { recursive: true, force: true, maxRetries: 5, retryDelay: 100 });
        } catch {
            /* Chrome may still hold a profile file on Windows; the temp dir is disposable */
        }
    }
}

const attempts = [
    () => tryConnectRemote('spawn+connect headless=new', ['--headless=new']),
    () => tryConnectRemote('spawn+connect headless=old', ['--headless=old']),
    () => tryLaunch('launch pipe', { pipe: true, args: [...baseArgs, '--headless=new'] }),
    () => tryLaunch('launch ws', { pipe: false, args: [...baseArgs, '--headless=new'] }),
    () =>
        tryLaunch('launch pipe+single-process', {
            pipe: true,
            args: [...baseArgs, '--headless=new', '--single-process'],
        }),
];

let lastErr;
for (const run of attempts) {
    try {
        await run();
        gha('notice', 'ok');
        process.exit(0);
    } catch (err) {
        lastErr = err;
        const msg = err instanceof Error ? err.message : String(err);
        console.error(`chrome-smoke: attempt failed: ${msg}`);
        gha('warning', msg);
    }
}

const finalMsg = `all attempts failed: ${lastErr instanceof Error ? lastErr.message : lastErr}`;
console.error(`chrome-smoke: ${finalMsg}`);
gha('error', finalMsg);
process.exit(1);
