/**
 * resume-composition — SSR hydrate/resume must not let ifBlock steal parent siblings.
 *
 * Reproduces the commercial debt: Card-like parent with v-if/v-else plus a sibling
 * host after the if. After resume, toggling the branch must leave the sibling alive
 * and interactive.
 */

import path from 'node:path';
import { pathToFileURL } from 'node:url';
import { parseHTML } from '../_lib/parse-html.ts';
import { createDirectIfBlock } from '../_lib/direct-inline-if.ts';
import { repoRoot } from '../_lib/repo-root.ts';

const root = repoRoot(import.meta.url);
const domHref = pathToFileURL(path.join(root, 'packages', 'runtimes', 'vmz-runtime', 'dist', 'faces', 'dom.js')).href;

function fail(msg) {
    console.error(`resume-composition GATE FAIL: ${msg}`);
    process.exit(1);
}

const { window } = parseHTML('<!DOCTYPE html><html><body></body></html>');
globalThis.window = window;
globalThis.document = window.document;
globalThis.HTMLElement = window.HTMLElement;
globalThis.Node = window.Node;
globalThis.DocumentFragment = window.DocumentFragment;
globalThis.Text = window.Text;
globalThis.Comment = window.Comment;

const { registerComponents, renderToString, hydrate, flushPending, mount } = await import(domHref);

class SiblingHost {
    static __vmzDirect = true;
    static __vmzState = ['clicks'];
    clicks = 0;
    static __vmzCreate(api) {
        const rootEl = api.el('div');
        api.attr(rootEl, 'data-fixture', 'sibling-host');
        const btn = api.el('button');
        api.attr(btn, 'type', 'button');
        api.attr(btn, 'data-fixture', 'sibling-btn');
        btn.appendChild(api.text('Sibling action'));
        api.on(btn, 'click', function () {
            this.clicks = (this.clicks || 0) + 1;
            const out = rootEl.querySelector('[data-fixture="sibling-count"]');
            if (out) out.textContent = String(this.clicks);
        });
        rootEl.appendChild(btn);
        const count = api.el('span');
        api.attr(count, 'data-fixture', 'sibling-count');
        count.appendChild(api.text('0'));
        rootEl.appendChild(count);
        return rootEl;
    }
}

/**
 * Parent: if/else branch + sibling component outside the if (commercial shape).
 */
class CompositionPage {
    static __vmzDirect = true;
    static __vmzState = ['showEmpty'];
    showEmpty = true;
    static __vmzCreate(api) {
        const rootEl = api.el('div');
        api.attr(rootEl, 'data-fixture', 'resume-composition');
        const block = createDirectIfBlock(
            api,
            this,
            ['showEmpty'],
            [
                {
                    cond: function () {
                        return this.showEmpty;
                    },
                    create: (api) => {
                        const wrap = api.el('div');
                        api.attr(wrap, 'data-fixture', 'branch-empty');
                        const btn = api.el('button');
                        api.attr(btn, 'type', 'button');
                        api.attr(btn, 'data-fixture', 'create-btn');
                        btn.appendChild(api.text('Create'));
                        api.on(btn, 'click', function () {
                            this.showEmpty = false;
                        });
                        wrap.appendChild(btn);
                        return wrap;
                    },
                },
                {
                    create: (api) => {
                        const wrap = api.el('div');
                        api.attr(wrap, 'data-fixture', 'branch-ready');
                        wrap.appendChild(api.text('Ready'));
                        return wrap;
                    },
                },
            ],
        );
        rootEl.appendChild(block);
        const sibling = api.component(this, 'SiblingHost', {}, null);
        rootEl.appendChild(sibling);
        return rootEl;
    }
}

/**
 * Card-like host: slot children are created after `component()` returns.
 * Resume must re-enter the host pool for those children (emit adoptEnter).
 */
class SlotCard {
    static __vmzDirect = true;
    static __vmzCreate(api) {
        const rootEl = api.el('div');
        api.attr(rootEl, 'data-fixture', 'slot-card');
        const slot = api.el('slot');
        rootEl.appendChild(slot);
        return rootEl;
    }
}

class SlotCompositionPage {
    static __vmzDirect = true;
    static __vmzState = ['showEmpty'];
    showEmpty = true;
    static __vmzCreate(api) {
        const rootEl = api.el('div');
        api.attr(rootEl, 'data-fixture', 'resume-slot-composition');
        const card = api.component(this, 'SlotCard', {}, null);
        // Mirror emit_component: adoptEnter host before projecting slot kids.
        api.adoptEnter(card);
        const block = createDirectIfBlock(
            api,
            this,
            ['showEmpty'],
            [
                {
                    cond: function () {
                        return this.showEmpty;
                    },
                    create: (api) => {
                        const wrap = api.el('div');
                        api.attr(wrap, 'data-fixture', 'slot-branch-empty');
                        const btn = api.el('button');
                        api.attr(btn, 'type', 'button');
                        api.attr(btn, 'data-fixture', 'slot-create-btn');
                        btn.appendChild(api.text('Create'));
                        api.on(btn, 'click', function () {
                            this.showEmpty = false;
                        });
                        wrap.appendChild(btn);
                        return wrap;
                    },
                },
                {
                    create: (api) => {
                        const wrap = api.el('div');
                        api.attr(wrap, 'data-fixture', 'slot-branch-ready');
                        wrap.appendChild(api.text('Ready'));
                        return wrap;
                    },
                },
            ],
        );
        api.projectDefaultSlot(card, block);
        const sibling = api.component(this, 'SiblingHost', {}, null);
        api.projectDefaultSlot(card, sibling);
        api.adoptLeave();
        rootEl.appendChild(card);
        return rootEl;
    }
}

registerComponents({ SiblingHost, CompositionPage, SlotCard, SlotCompositionPage });

console.log('resume-composition: SSR → hydrate…');
const html = await renderToString(CompositionPage, { props: {} });
if (!html.includes('data-fixture="branch-empty"')) fail(`SSR missing empty branch: ${html}`);
if (!html.includes('data-fixture="sibling-host"')) fail(`SSR missing sibling host: ${html}`);
if (html.includes('data-fixture="branch-ready"')) fail(`SSR must not render else branch: ${html}`);

const { window: live } = parseHTML(`<!DOCTYPE html><html><body><div id="app">${html}</div></body></html>`);
globalThis.window = live;
globalThis.document = live.document;
globalThis.HTMLElement = live.HTMLElement;
globalThis.Node = live.Node;
globalThis.DocumentFragment = live.DocumentFragment;
globalThis.Text = live.Text;
globalThis.Comment = live.Comment;

const app = live.document.getElementById('app');
if (!app) fail('missing #app');
const inst = await hydrate(CompositionPage, app);

const siblingBefore = app.querySelector('[data-fixture="sibling-host"]');
if (!siblingBefore) fail('after hydrate: sibling host missing');
const siblingHostEl = siblingBefore;

console.log('resume-composition: switch if → else, sibling must survive…');
const createBtn = app.querySelector('[data-fixture="create-btn"]');
if (!createBtn) fail('create button missing after hydrate');
// Drive the branch via instance field (same dep ifBlock registered) — proves
// sibling survival independent of click wiring.
inst.showEmpty = false;
await flushPending(inst);

if (app.querySelector('[data-fixture="branch-empty"]')) fail('empty branch still present after switch');
if (!app.querySelector('[data-fixture="branch-ready"]')) fail('ready branch missing after switch');

const siblingAfter = app.querySelector('[data-fixture="sibling-host"]');
if (!siblingAfter) fail('sibling host removed when if/else switched (scoped adopt regression)');
if (siblingAfter !== siblingHostEl) {
    console.log('resume-composition: note sibling host node identity changed (allowed if interactive)');
}

console.log('resume-composition: sibling click after switch…');
const sibBtn = app.querySelector('[data-fixture="sibling-btn"]');
if (!sibBtn) fail('sibling button missing after switch');
sibBtn.dispatchEvent(new live.Event('click', { bubbles: true }));
const count = app.querySelector('[data-fixture="sibling-count"]')?.textContent;
if (count !== '1') fail(`sibling click dead after if switch, count=${count}`);

// Click path on a fresh hydrate: create button must flip the branch too.
console.log('resume-composition: create-btn click flips branch on fresh hydrate…');
const html2 = await renderToString(CompositionPage, { props: {} });
const { window: live2 } = parseHTML(`<!DOCTYPE html><html><body><div id="app">${html2}</div></body></html>`);
globalThis.window = live2;
globalThis.document = live2.document;
globalThis.HTMLElement = live2.HTMLElement;
globalThis.Node = live2.Node;
globalThis.DocumentFragment = live2.DocumentFragment;
globalThis.Text = live2.Text;
globalThis.Comment = live2.Comment;
const app2 = live2.document.getElementById('app');
const inst2 = await hydrate(CompositionPage, app2);
const createBtn2 = app2.querySelector('[data-fixture="create-btn"]');
if (!createBtn2) fail('create button missing on second hydrate');
createBtn2.dispatchEvent(new live2.Event('click', { bubbles: true }));
await flushPending(inst2);
if (!app2.querySelector('[data-fixture="branch-ready"]')) fail('create-btn click did not switch branch');
if (!app2.querySelector('[data-fixture="sibling-host"]')) fail('sibling lost after create-btn click switch');

console.log('resume-composition GATE PASS: if/else switch keeps sibling host interactive');

console.log('resume-composition: Card slot projection shape…');
const htmlSlot = await renderToString(SlotCompositionPage, { props: {} });
if (!htmlSlot.includes('data-fixture="slot-branch-empty"')) fail(`SSR slot missing empty branch: ${htmlSlot}`);
if (!htmlSlot.includes('data-fixture="sibling-host"')) fail(`SSR slot missing sibling host: ${htmlSlot}`);

const { window: liveSlot } = parseHTML(`<!DOCTYPE html><html><body><div id="app">${htmlSlot}</div></body></html>`);
globalThis.window = liveSlot;
globalThis.document = liveSlot.document;
globalThis.HTMLElement = liveSlot.HTMLElement;
globalThis.Node = liveSlot.Node;
globalThis.DocumentFragment = liveSlot.DocumentFragment;
globalThis.Text = liveSlot.Text;
globalThis.Comment = liveSlot.Comment;
const appSlot = liveSlot.document.getElementById('app');
const instSlot = await hydrate(SlotCompositionPage, appSlot);
const siblingSlotBefore = appSlot.querySelector('[data-fixture="sibling-host"]');
if (!siblingSlotBefore) fail('slot hydrate: sibling host missing');
instSlot.showEmpty = false;
await flushPending(instSlot);
if (!appSlot.querySelector('[data-fixture="slot-branch-ready"]')) fail('slot: ready branch missing after switch');
if (!appSlot.querySelector('[data-fixture="sibling-host"]')) {
    fail('slot: sibling host removed when if/else switched inside Card projection');
}
const sibBtnSlot = appSlot.querySelector('[data-fixture="sibling-btn"]');
if (!sibBtnSlot) fail('slot: sibling button missing after switch');
sibBtnSlot.dispatchEvent(new liveSlot.Event('click', { bubbles: true }));
const countSlot = appSlot.querySelector('[data-fixture="sibling-count"]')?.textContent;
if (countSlot !== '1') fail(`slot: sibling click dead after if switch, count=${countSlot}`);

console.log('resume-composition GATE PASS: Card slot if/else keeps projected sibling interactive');

console.log('resume-composition: nested Button slot must not steal Card siblings…');

/** Label host with its own `<slot>` — mirrors `@vmz/ui` Button. */
class NestedLabel {
    static __vmzDirect = true;
    static __vmzCreate(api) {
        const rootEl = api.el('button');
        api.attr(rootEl, 'type', 'button');
        api.attr(rootEl, 'data-fixture', 'nested-label');
        const slot = api.el('slot');
        rootEl.appendChild(slot);
        return rootEl;
    }
}

class NestedSlotStealPage {
    static __vmzDirect = true;
    static __vmzState = ['showEmpty'];
    showEmpty = true;
    static __vmzCreate(api) {
        const rootEl = api.el('div');
        api.attr(rootEl, 'data-fixture', 'nested-slot-steal');
        const card = api.component(this, 'SlotCard', {}, null);
        api.adoptEnter(card);
        const block = createDirectIfBlock(
            api,
            this,
            ['showEmpty'],
            [
                {
                    cond: function () {
                        return this.showEmpty;
                    },
                    create: (api) => {
                        const wrap = api.el('div');
                        api.attr(wrap, 'data-fixture', 'nested-branch-empty');
                        const label = api.component(this, 'NestedLabel', {}, null);
                        api.adoptEnter(label);
                        const t = api.text('Create');
                        api.projectDefaultSlot(label, t);
                        api.adoptLeave();
                        wrap.appendChild(label);
                        return wrap;
                    },
                },
                {
                    create: (api) => {
                        const wrap = api.el('div');
                        api.attr(wrap, 'data-fixture', 'nested-branch-ready');
                        wrap.appendChild(api.text('Ready'));
                        return wrap;
                    },
                },
            ],
        );
        api.projectDefaultSlot(card, block);
        const sibling = api.el('div');
        api.attr(sibling, 'data-fixture', 'nested-sibling');
        sibling.appendChild(api.text('Sibling outside if'));
        api.projectDefaultSlot(card, sibling);
        api.adoptLeave();
        rootEl.appendChild(card);
        return rootEl;
    }
}

registerComponents({ NestedLabel, NestedSlotStealPage });

const htmlSteal = await renderToString(NestedSlotStealPage, { props: {} });
const { window: liveSteal } = parseHTML(`<!DOCTYPE html><html><body><div id="app">${htmlSteal}</div></body></html>`);
globalThis.window = liveSteal;
globalThis.document = liveSteal.document;
globalThis.HTMLElement = liveSteal.HTMLElement;
globalThis.Node = liveSteal.Node;
globalThis.DocumentFragment = liveSteal.DocumentFragment;
globalThis.Text = liveSteal.Text;
globalThis.Comment = liveSteal.Comment;
const appSteal = liveSteal.document.getElementById('app');
const instSteal = await hydrate(NestedSlotStealPage, appSteal);
const siblingSteal = appSteal.querySelector('[data-fixture="nested-sibling"]');
if (!siblingSteal) fail('nested-slot-steal: sibling missing after hydrate');
const nestedBtn = appSteal.querySelector('[data-fixture="nested-label"]');
if (nestedBtn && nestedBtn.contains(siblingSteal)) {
    fail('nested-slot-steal: Card sibling projected into NestedLabel button slot (querySelector slot bug)');
}
instSteal.showEmpty = false;
await flushPending(instSteal);
if (!appSteal.querySelector('[data-fixture="nested-branch-ready"]')) fail('nested-slot-steal: ready branch missing');
if (!appSteal.querySelector('[data-fixture="nested-sibling"]')) {
    fail('nested-slot-steal: sibling removed after if switch (was nested under label)');
}

console.log('resume-composition GATE PASS: nested label slot does not steal Card siblings');

console.log('resume-composition: ifBlock-rooted Button keeps projected label…');

/** Mirrors `@vmz/ui` Button: create returns ifBlock fragment (a vs button). */
class IfRootButton {
    static __vmzDirect = true;
    static __vmzHostBox = 'contents';
    href = '';
    static __vmzCreate(api) {
        return createDirectIfBlock(
            api,
            this,
            ['href'],
            [
                {
                    cond: function () {
                        return this.href;
                    },
                    create: (api) => {
                        const a = api.el('a');
                        api.attr(a, 'class', 'vmz-ui-btn');
                        api.attr(a, 'data-vmz-ui', 'button');
                        const slot = api.el('slot');
                        a.appendChild(slot);
                        return a;
                    },
                },
                {
                    create: (api) => {
                        const btn = api.el('button');
                        api.attr(btn, 'type', 'submit');
                        api.attr(btn, 'class', 'vmz-ui-btn');
                        api.attr(btn, 'data-vmz-ui', 'button');
                        const slot = api.el('slot');
                        btn.appendChild(slot);
                        return btn;
                    },
                },
            ],
        );
    }
}

class IfRootButtonPage {
    static __vmzDirect = true;
    static __vmzCreate(api) {
        const rootEl = api.el('div');
        api.attr(rootEl, 'data-fixture', 'if-root-button-page');
        const wrap = api.el('div');
        api.attr(wrap, 'data-fixture', 'if-root-actions');
        const host = api.component(this, 'IfRootButton', {}, null);
        api.adoptEnter(host);
        api.projectDefaultSlot(host, api.text('Confirm'));
        api.adoptLeave();
        wrap.appendChild(host);
        rootEl.appendChild(wrap);
        return rootEl;
    }
}

registerComponents({ IfRootButton, IfRootButtonPage });

const htmlBtn = await renderToString(IfRootButtonPage, { props: {} });
if (!htmlBtn.includes('Confirm')) fail(`SSR if-root Button missing label: ${htmlBtn}`);
const { window: liveBtn } = parseHTML(`<!DOCTYPE html><html><body><div id="app">${htmlBtn}</div></body></html>`);
globalThis.window = liveBtn;
globalThis.document = liveBtn.document;
globalThis.HTMLElement = liveBtn.HTMLElement;
globalThis.Node = liveBtn.Node;
globalThis.DocumentFragment = liveBtn.DocumentFragment;
globalThis.Text = liveBtn.Text;
globalThis.Comment = liveBtn.Comment;
const appBtn = liveBtn.document.getElementById('app');
await hydrate(IfRootButtonPage, appBtn);
const confirmBtn = [...appBtn.querySelectorAll('[data-fixture="if-root-actions"] button.vmz-ui-btn')].find((b) =>
    (b.textContent || '').includes('Confirm'),
);
if (!confirmBtn) {
    const snap = {
        html: appBtn.innerHTML.slice(0, 500),
        buttons: [...appBtn.querySelectorAll('button')].map((b) => (b.textContent || '').trim()),
    };
    fail(`if-root Button label lost after hydrate (fragment __vmzDomRoot): ${JSON.stringify(snap)}`);
}

console.log('resume-composition GATE PASS: ifBlock-rooted Button keeps projected label');

console.log('resume-composition: inline SVG keeps the SVG namespace and attribute case…');

const SVG_NS = 'http://www.w3.org/2000/svg';

/** Mirrors a hand-written `<svg viewBox=…>` block in a page template. */
class SvgIconPage {
    static __vmzDirect = true;
    static __vmzCreate(api) {
        const rootEl = api.el('div');
        api.attr(rootEl, 'data-fixture', 'svg-page');
        const svg = api.el('svg');
        api.attr(svg, 'viewBox', '0 0 16 16');
        api.attr(svg, 'width', '16');
        api.attr(svg, 'height', '16');
        // Emitted templates bracket every element subtree with adoptEnter/Leave.
        api.adoptEnter(svg);
        const path = api.el('path');
        api.attr(path, 'd', 'M0 0h16v16H0z');
        svg.appendChild(path);
        api.adoptLeave();
        rootEl.appendChild(svg);
        return rootEl;
    }
}

registerComponents({ SvgIconPage });

const htmlSvg = await renderToString(SvgIconPage, { props: {} });
if (!htmlSvg.includes('viewBox="0 0 16 16"')) fail(`SSR lost SVG attribute case: ${htmlSvg}`);
if (!htmlSvg.includes('data-fixture="svg-page"')) fail(`SSR missing svg page root: ${htmlSvg}`);

const { window: liveSvg } = parseHTML(`<!DOCTYPE html><html><body><div id="app">${htmlSvg}</div></body></html>`);
globalThis.window = liveSvg;
globalThis.document = liveSvg.document;
globalThis.HTMLElement = liveSvg.HTMLElement;
globalThis.Node = liveSvg.Node;
globalThis.DocumentFragment = liveSvg.DocumentFragment;
globalThis.Text = liveSvg.Text;
globalThis.Comment = liveSvg.Comment;
const appSvg = liveSvg.document.getElementById('app');
await hydrate(SvgIconPage, appSvg);
const svgAdopted = appSvg.querySelector('svg');
if (!svgAdopted || svgAdopted.namespaceURI !== SVG_NS) {
    fail(`resume: svg lost namespace (${svgAdopted?.namespaceURI})`);
}
if (svgAdopted.getAttribute('viewBox') !== '0 0 16 16') {
    fail(`resume: viewBox lost (attrs=${[...svgAdopted.attributes].map((a) => a.name).join(',')})`);
}
if (!appSvg.querySelector('svg path') || appSvg.querySelector('svg path').namespaceURI !== SVG_NS) {
    const p = appSvg.querySelector('svg path');
    fail(`resume: svg child created outside the SVG namespace (ns=${p?.namespaceURI}, html=${appSvg.innerHTML})`);
}

// Fresh client render (no SSR pool): el/createElement must still pick SVG NS.
const { window: liveFresh } = parseHTML('<!DOCTYPE html><html><body><div id="app"></div></body></html>');
globalThis.window = liveFresh;
globalThis.document = liveFresh.document;
globalThis.HTMLElement = liveFresh.HTMLElement;
globalThis.Node = liveFresh.Node;
globalThis.DocumentFragment = liveFresh.DocumentFragment;
globalThis.Text = liveFresh.Text;
globalThis.Comment = liveFresh.Comment;
const appFresh = liveFresh.document.getElementById('app');
await mount(SvgIconPage, appFresh, {});
const svgFresh = appFresh.querySelector('svg');
if (!svgFresh || svgFresh.namespaceURI !== SVG_NS) {
    fail(`fresh render: svg got HTML namespace (${svgFresh?.namespaceURI})`);
}
if (svgFresh.getAttribute('viewBox') !== '0 0 16 16') {
    fail(`fresh render: viewBox lost (attrs=${[...svgFresh.attributes].map((a) => a.name).join(',')})`);
}
if (!appFresh.querySelector('svg path') || appFresh.querySelector('svg path').namespaceURI !== SVG_NS) {
    fail('fresh render: svg child created outside the SVG namespace');
}

console.log('resume-composition GATE PASS: inline SVG children keep the SVG namespace');

