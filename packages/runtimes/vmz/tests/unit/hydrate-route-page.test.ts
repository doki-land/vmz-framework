import { parseHTML } from '../conformance/_lib/parse-html.ts';
import { describe, it } from 'node:test';
import { expect } from '../../../../../scripts/test/expect.mjs';
import { hydrateRoute, hydrateRoutePage } from '@vmz/core/dom/browser';

function makeLayout() {
    class Layout {
        static __vmzDirect = true;
        static __vmzState = ['x'];
        static __vmzPlan = { root_ids: [0], nodes: [{ kind: 'el', id: 0, tag: 'div' }] };
        onMount() {
            this.x = 1;
        }
        static __vmzCreate(api) {
            const root = api.el('div');
            root.className = 'layout';
            const title = api.el('p');
            title.textContent = 'layout-here';
            root.appendChild(title);
            root.appendChild(api.el('slot'));
            return root;
        }
    }
    return Layout;
}

function makeElementPage() {
    class ElementPage {
        static __vmzDirect = true;
        static __vmzPlan = { root_ids: [0], nodes: [{ kind: 'el', id: 0, tag: 'div' }] };
        static __vmzCreate(api) {
            const root = api.el('div');
            root.className = 'page-a';
            const h1 = api.el('h1');
            h1.textContent = 'page-a-title';
            root.appendChild(h1);
            return root;
        }
    }
    return ElementPage;
}

function makeComponentRootPage() {
    class Board {
        static __vmzDirect = true;
        static __vmzTag = 'Board';
        static __vmzPlan = { root_ids: [0], nodes: [{ kind: 'el', id: 0, tag: 'section' }] };
        static __vmzCreate(api) {
            const root = api.el('section');
            root.className = 'page-b';
            const h1 = api.el('h1');
            h1.textContent = 'page-b-title';
            root.appendChild(h1);
            return root;
        }
    }
    class ComponentRootPage {
        static __vmzDirect = true;
        static __vmzTag = 'ComponentRootPage';
        static __vmzPlan = { root_ids: [0], nodes: [{ kind: 'component', id: 0, tag: 'Board' }] };
        static __vmzCreate(api) {
            return api.component(this, Board, {}, null);
        }
    }
    return ComponentRootPage;
}

describe('hydrateRoutePage layout retention', () => {
    it('mounts a component-rooted page after an element-rooted page', async () => {
        const { window } = parseHTML('<!doctype html><html><body><div id="app"></div></body></html>');
        globalThis.window = window;
        globalThis.document = window.document;
        globalThis.HTMLElement = window.HTMLElement;
        globalThis.Node = window.Node;
        globalThis.Element = window.Element;

        const Layout = makeLayout();
        const ElementPage = makeElementPage();
        const ComponentRootPage = makeComponentRootPage();
        const app = document.getElementById('app');

        await hydrateRoute(ElementPage, app, {}, [Layout]);
        expect(app.innerText).toContain('page-a-title');

        await hydrateRoutePage(ComponentRootPage, app, {});
        expect(app.innerText).toContain('page-b-title');
        expect(app.innerText).not.toContain('page-a-title');
        expect(app.innerText).toContain('layout-here');
        expect(Boolean(app.querySelector('[data-vmz="Board"]'))).toBeTruthy();
    });
});