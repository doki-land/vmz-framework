/**
 * WeChat packaging files from `.vmz` via vmz-generator.
 * verify id: miniprogram-wechat-pack
 *
 * Compiler orchestrates emit_wechat_wxml / print_wxss. WXML is not authoring
 * truth; adapters must not own this printer. Not a WeChat support claim.
 */

import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import zlib from 'node:zlib';
import { createWorkspace, lowerMiniprogramWechatPackagingJson, prepareWechatPackaging } from 'vmz';

function fail(msg: string): never {
    console.error(`miniprogram-wechat-pack FAIL: ${msg}`);
    process.exit(1);
}

function decodePngRgba(bytes: Buffer): { width: number; height: number; pixels: Buffer } {
    if (bytes.subarray(0, 8).toString('latin1') !== '\x89PNG\r\n\x1a\n') fail('not a PNG');
    let offset = 8;
    let width = 0;
    let height = 0;
    let colorType = 0;
    const idat: Buffer[] = [];
    while (offset < bytes.length) {
        const length = bytes.readUInt32BE(offset);
        const type = bytes.subarray(offset + 4, offset + 8).toString('latin1');
        const data = bytes.subarray(offset + 8, offset + 8 + length);
        offset += 12 + length;
        if (type === 'IHDR') {
            width = data.readUInt32BE(0);
            height = data.readUInt32BE(4);
            if (data[8] !== 8 || data[9] !== 6) fail(`unsupported PNG format depth=${data[8]} color=${data[9]}`);
            colorType = 6;
        } else if (type === 'IDAT') {
            idat.push(data);
        } else if (type === 'IEND') {
            break;
        }
    }
    if (!width || !height || colorType !== 6) fail('PNG missing RGBA IHDR');
    const raw = zlib.inflateSync(Buffer.concat(idat));
    const bpp = 4;
    const stride = width * bpp;
    const pixels = Buffer.alloc(stride * height);
    for (let y = 0; y < height; y += 1) {
        const filter = raw[y * (stride + 1)];
        const row = raw.subarray(y * (stride + 1) + 1, (y + 1) * (stride + 1));
        const out = pixels.subarray(y * stride, (y + 1) * stride);
        const prev = y > 0 ? pixels.subarray((y - 1) * stride, y * stride) : null;
        for (let i = 0; i < stride; i += 1) {
            const left = i >= bpp ? out[i - bpp] : 0;
            const up = prev ? prev[i] : 0;
            const upLeft = prev && i >= bpp ? prev[i - bpp] : 0;
            let value = row[i];
            if (filter === 1) value += left;
            else if (filter === 2) value += up;
            else if (filter === 3) value += Math.floor((left + up) / 2);
            else if (filter === 4) {
                const estimate = left + up - upLeft;
                const pa = Math.abs(estimate - left);
                const pb = Math.abs(estimate - up);
                const pc = Math.abs(estimate - upLeft);
                value += pa <= pb && pa <= pc ? left : pb <= pc ? up : upLeft;
            } else if (filter !== 0) fail(`unsupported PNG filter ${filter}`);
            out[i] = value & 0xff;
        }
    }
    return { width, height, pixels };
}

function pixelAt(png: { width: number; pixels: Buffer }, x: number, y: number): number[] {
    const index = (y * png.width + x) * 4;
    return [png.pixels[index], png.pixels[index + 1], png.pixels[index + 2], png.pixels[index + 3]];
}

console.log('miniprogram-wechat-pack: build rewrite-mini home-shaped page…');
const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'vmz-mini-wechat-'));
fs.mkdirSync(path.join(dir, 'src', 'pages'), { recursive: true });
fs.mkdirSync(path.join(dir, 'assets'), { recursive: true });
// Product fixtures for the two rasterizer regressions: `clipPath` must clip,
// `use` must inherit paint from the referenced shape.
const tabSvg =
    '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"><defs><clipPath id="left"><rect width="5" height="10"/></clipPath></defs><rect width="10" height="10" fill="#ff0000" clip-path="url(#left)"/></svg>';
const tabMeSvg =
    '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"><defs><path id="box" d="M0 0 H10 V10 H0 Z"/></defs><use href="#box" fill="#ff0000"/></svg>';
fs.writeFileSync(path.join(dir, 'assets', 'tab-home.svg'), tabSvg);
fs.writeFileSync(path.join(dir, 'assets', 'tab-me.svg'), tabMeSvg);
fs.writeFileSync(
    path.join(dir, 'src', 'pages', 'home.vmz'),
    `<router>
{
  path: "/",
  tab: { order: 0, label: "首页", icon: "assets/tab-home.svg" },
}
</router>
<template>
  <div class="page">
    <div class="loc" @click="onStore">{{ store }}</div>
    <div class="deal" v-for="item in deals" :key="item.id">{{ item.title }}</div>
    <div v-if="showBanner">banner</div>
  </div>
</template>
<style>
.page { padding: 24rpx; color: #3d6b2f; }
</style>
<script client>
export default class HomePage {
  store = 'Waitrose';
  deals = [{ id: 'd1', title: 'deal' }];
  showBanner = true;
  onStore() { this.store = 'Waitrose 静安店'; }
}
</script>
`,
);
fs.writeFileSync(
    path.join(dir, 'src', 'pages', 'me.vmz'),
    `<router>
{
  tab: { order: 1, label: "我的", icon: "assets/tab-me.svg" },
}
</router>
<template>
  <div class="page">me</div>
</template>
<style>
.me-only { color: #c00; }
</style>
<script client>
export default class MePage {}
</script>
`,
);
fs.writeFileSync(
    path.join(dir, 'src', 'Application.vmz'),
    `<template><slot /></template>
<script client>
export default class Application {}
</script>
`,
);

const outDir = path.join(dir, 'dist');
const ws = createWorkspace({ root: dir, outDir });
const built = ws.build();
if ((built.diagnostics || []).some((d: { severity?: string }) => d.severity === 'error')) {
    fail(`build errors: ${JSON.stringify(built.diagnostics)}`);
}

console.log('miniprogram-wechat-pack: prepare + lower WeChat packaging…');
await prepareWechatPackaging(dir);
const report = JSON.parse(lowerMiniprogramWechatPackagingJson(dir));
if (report.schema !== 'vmz.target.mini_wechat_pack.v0') fail(`schema ${report.schema}`);
if (report.status !== 'ready') {
    fail(`status ${report.status}: ${JSON.stringify(report.diagnostics)}`);
}
if (report.printer !== 'vmz-generator') fail(`printer ${report.printer}`);
if (report.packRoot !== 'dist/wechat') fail(`packRoot ${report.packRoot}`);

const dep = JSON.parse(fs.readFileSync(path.join(dir, 'dist', 'vmz-deployment.json'), 'utf8'));
const homeUnit = (dep.units || []).find((u: { chunkId?: string }) => u.chunkId === 'pages/home');
if (homeUnit?.pathPattern !== '/') {
    fail(`Browser pathPattern want / for pages/home, got ${JSON.stringify(homeUnit)}`);
}

const pack = path.join(dir, 'dist', 'wechat');
const wxmlPath = path.join(pack, 'pages', 'home', 'home.wxml');
const wxssPath = path.join(pack, 'pages', 'home', 'home.wxss');
const pageJsPath = path.join(pack, 'pages', 'home', 'home.js');
const appJsonPath = path.join(pack, 'app.json');
const appJsPath = path.join(pack, 'app.js');
const projectPath = path.join(pack, 'project.config.json');
if (!fs.existsSync(wxmlPath)) fail(`missing ${wxmlPath}`);
if (!fs.existsSync(wxssPath)) fail(`missing ${wxssPath}`);
if (!fs.existsSync(pageJsPath)) fail(`missing ${pageJsPath}`);
if (!fs.existsSync(appJsonPath)) fail(`missing ${appJsonPath}`);
if (!fs.existsSync(appJsPath)) fail(`missing ${appJsPath}`);
if (!fs.existsSync(projectPath)) fail(`missing ${projectPath}`);

const wxml = fs.readFileSync(wxmlPath, 'utf8');
if (!wxml.includes('<view class="page">')) fail(`page view missing: ${wxml}`);
if (!wxml.includes('bindtap="onStore"')) fail(`bindtap missing: ${wxml}`);
if (!/wx:for="\{\{b\.B_\d+\}\}"/.test(wxml)) {
    fail(`wx:for must use BindingId path b.B_*: ${wxml}`);
}
if (!/wx:if="\{\{b\.B_\d+\}\}"/.test(wxml)) {
    fail(`wx:if must use BindingId path b.B_*: ${wxml}`);
}
if (wxml.includes('@click')) fail(`author event leaked: ${wxml}`);

const wxss = fs.readFileSync(wxssPath, 'utf8');
if (!wxss.includes('24rpx')) fail(`rpx missing: ${wxss}`);
if (wxss.includes('me-only')) fail(`home wxss leaked me-only: ${wxss}`);
if (wxss.includes('vmz-style') || /@import\s+["'].*vmz\.css/.test(wxss)) {
    fail(`page wxss must not pull full vmz-style.css: ${wxss}`);
}
const meWxss = fs.readFileSync(path.join(pack, 'pages', 'me', 'me.wxss'), 'utf8');
if (!meWxss.includes('me-only')) fail(`me wxss missing me-only: ${meWxss}`);
if (meWxss.includes('24rpx')) fail(`me wxss leaked home padding: ${meWxss}`);

const pageJs = fs.readFileSync(pageJsPath, 'utf8');
if (!pageJs.includes('b:')) fail(`page data missing BindingId root b: ${pageJs}`);
if (!/B_\d+\s*:/.test(pageJs)) fail(`page data missing B_* seeds: ${pageJs}`);
if (!pageJs.includes('Waitrose')) fail(`page data/share missing Waitrose: ${pageJs}`);
if (!/B_\d+\s*:\s*true/.test(pageJs) && !/B_\d+\s*:\s*\[/.test(pageJs)) {
    fail(`page BindingId seeds should include literal inits (bool/array): ${pageJs}`);
}
if (/\bstore\s*:/.test(pageJs)) {
    fail(`page data must seed b.B_* not field name store: ${pageJs}`);
}
if (/\bdeals\s*:/.test(pageJs)) {
    fail(`page data must seed b.B_* not field name deals: ${pageJs}`);
}
if (/\bshowBanner\s*:/.test(pageJs)) {
    fail(`page data must seed b.B_* not field name showBanner: ${pageJs}`);
}
if (!pageJs.includes('onShareAppMessage')) fail('page js missing onShareAppMessage');
if (!pageJs.includes('getTabBar')) fail(`tab page missing getTabBar: ${pageJs}`);

const app = JSON.parse(fs.readFileSync(appJsonPath, 'utf8'));
if (!(app.pages || []).includes('pages/home/home')) {
    fail(`app.json pages ${JSON.stringify(app.pages)}`);
}
if ((app.pages || []).includes('pages/index/index')) {
    fail(`Mini must not invent pages/index from Browser path /: ${JSON.stringify(app.pages)}`);
}
if (app.window?.navigationBarBackgroundColor !== '#3D6B2F') {
    fail(`nav bg ${app.window?.navigationBarBackgroundColor}`);
}
const project = JSON.parse(fs.readFileSync(projectPath, 'utf8'));
if (project.compileType !== 'miniprogram') fail(`compileType ${project.compileType}`);
if (project.miniprogramRoot !== './') fail(`miniprogramRoot ${project.miniprogramRoot}`);
if (String(project.miniprogramRoot).includes('miniprogram/')) {
    fail(`DevTools must open dist/wechat flat root, not nested miniprogram/: ${project.miniprogramRoot}`);
}
if (project.appid !== 'touristappid') fail(`default appid ${project.appid}`);
if (!fs.readFileSync(appJsPath, 'utf8').includes('App(')) fail('app.js missing App()');
const pageJson = JSON.parse(fs.readFileSync(path.join(pack, 'pages', 'home', 'home.json'), 'utf8'));
if (pageJson.enableShareAppMessage !== true) {
    fail(`enableShareAppMessage ${pageJson.enableShareAppMessage}`);
}
if (app.tabBar?.custom !== true) fail(`custom tabBar required: ${JSON.stringify(app.tabBar)}`);
if (!Array.isArray(app.tabBar?.list) || app.tabBar.list.length !== 2) {
    fail(`tabBar.list ${JSON.stringify(app.tabBar)}`);
}
if (app.tabBar.list[0]?.text !== '首页' || app.tabBar.list[0]?.iconPath !== 'assets/tab-home.png') {
    fail(`tab 0 ${JSON.stringify(app.tabBar.list[0])}`);
}
const customTabJs = path.join(pack, 'custom-tab-bar', 'index.js');
if (!fs.existsSync(customTabJs)) fail('custom-tab-bar/index.js missing');
if (!fs.readFileSync(customTabJs, 'utf8').includes('switchTab')) {
    fail('custom-tab-bar missing switchTab');
}
const tabPng = path.join(pack, 'assets', 'tab-home.png');
const tabOn = path.join(pack, 'assets', 'tab-home-on.png');
if (!fs.existsSync(tabPng) || !fs.existsSync(tabOn)) fail('tab png missing');
const pngHead = fs.readFileSync(tabPng).subarray(0, 4);
if (pngHead[0] !== 0x89 || pngHead[1] !== 0x50 || pngHead[2] !== 0x4e || pngHead[3] !== 0x47) {
    fail('tab-home.png is not PNG');
}
const homeIcon = decodePngRgba(fs.readFileSync(tabPng));
if (homeIcon.width !== 81 || homeIcon.height !== 81) fail(`tab icon size ${homeIcon.width}x${homeIcon.height}`);
const homeLeft = pixelAt(homeIcon, 10, 40);
if (homeLeft[0] < 230 || homeLeft[1] > 30 || homeLeft[2] > 30 || homeLeft[3] < 230) {
    fail(`clipPath left half must stay red: ${JSON.stringify(homeLeft)}`);
}
if (pixelAt(homeIcon, 70, 40)[3] > 30) {
    fail(`clipPath right half must be transparent: ${JSON.stringify(pixelAt(homeIcon, 70, 40))}`);
}
const meIcon = decodePngRgba(fs.readFileSync(path.join(pack, 'assets', 'tab-me.png')));
if (meIcon.width !== 81 || meIcon.height !== 81) fail(`tab me icon size ${meIcon.width}x${meIcon.height}`);
for (const x of [10, 70]) {
    const pixel = pixelAt(meIcon, x, 40);
    if (pixel[0] < 230 || pixel[1] > 30 || pixel[2] > 30 || pixel[3] < 230) {
        fail(`use paint at x=${x} must be red: ${JSON.stringify(pixel)}`);
    }
}

const wsReport = JSON.parse(ws.lowerMiniprogramWechatPackaging());
if (wsReport.status !== 'ready') fail(`workspace lower ${wsReport.status}`);

fs.writeFileSync(
    path.join(dir, 'vmz.config.ts'),
    `export default {
  delivery: {
    packaging: {
      wechat: { appId: 'wx47094018073f0644', projectName: 'waitrose-vmz-shell', title: 'Waitrose' },
    },
  },
};
`,
);
await prepareWechatPackaging(dir);
const configured = JSON.parse(lowerMiniprogramWechatPackagingJson(dir));
if (configured.status !== 'ready') fail(`configured pack ${configured.status}`);
const project2 = JSON.parse(fs.readFileSync(projectPath, 'utf8'));
if (project2.appid !== 'wx47094018073f0644') fail(`configured appid ${project2.appid}`);
if (project2.projectname !== 'waitrose-vmz-shell') fail(`configured projectname ${project2.projectname}`);
const app2 = JSON.parse(fs.readFileSync(appJsonPath, 'utf8'));
if (app2.window?.navigationBarTitleText !== 'Waitrose') {
    fail(`configured title ${app2.window?.navigationBarTitleText}`);
}
const pageJs2 = fs.readFileSync(pageJsPath, 'utf8');
if (!pageJs2.includes('Waitrose')) fail(`configured share title ${pageJs2}`);

// Sync native pack must consume the prepared snapshot, not re-read the config.
fs.writeFileSync(
    path.join(dir, 'vmz.config.ts'),
    `export default { delivery: { packaging: { wechat: { appId: 'wx-late-mutation' } } } };\n`,
);
const reused = JSON.parse(lowerMiniprogramWechatPackagingJson(dir));
if (reused.status !== 'ready') fail(`snapshot reuse pack ${reused.status}`);
if (JSON.parse(fs.readFileSync(projectPath, 'utf8')).appid !== 'wx47094018073f0644') {
    fail('sync pack must reuse the prepared snapshot, not re-evaluate vmz.config.ts');
}

ws.dispose();
fs.rmSync(dir, { recursive: true, force: true });
console.log('miniprogram-wechat-pack PASS: dist/wechat DevTools project via vmz-generator');
