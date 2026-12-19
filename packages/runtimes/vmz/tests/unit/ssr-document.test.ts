/**
 * In-tree SSR document: template parsing, serialization, attributes, style and
 * selector queries used by the server renderer and generated row kernels.
 */
import { afterEach, describe, it } from 'node:test';
import { expect } from '../../../../../scripts/test/expect.mjs';
import { createSsrDocument, createSsrWindow } from '../../../vmz-runtime/src/ssr/ssr-dom.js';
import { ensureSsrDocument } from '../../../vmz-runtime/src/ssr/document.js';

afterEach(() => {
    delete (globalThis as any).document;
    delete (globalThis as any).window;
});

describe('SSR document', () => {
    it('creates the default document frame and elements with namespaces', () => {
        const document = createSsrDocument();
        expect(document.documentElement.tagName).toBe('HTML');
        expect(document.head.tagName).toBe('HEAD');
        expect(document.body.tagName).toBe('BODY');

        const div = document.createElement('DIV');
        div.setAttribute('class', 'box');
        div.className = 'next';
        div.id = 'main';
        expect(div.tagName).toBe('DIV');
        expect(div.getAttribute('class')).toBe('next');
        expect(div.getAttribute('id')).toBe('main');

        const svg = document.createElementNS('http://www.w3.org/2000/svg', 'linearGradient');
        expect(svg.tagName).toBe('linearGradient');
        svg.setAttribute('viewBox', '0 0 24 24');
        expect(svg.getAttribute('viewBox')).toBe('0 0 24 24');
    });

    it('parses and serializes template innerHTML with decoded entities and escaped output', () => {
        const document = createSsrDocument();
        const tpl = document.createElement('template');
        tpl.innerHTML = '<article class="deal" data-id="7"><h3>A &amp; B</h3><img src="/x.png"><p>text</p></article>';
        const root = tpl.content.firstElementChild;
        expect(root.tagName).toBe('ARTICLE');
        expect(root.getAttribute('data-id')).toBe('7');
        expect(root.querySelector('h3').textContent).toBe('A & B');
        expect(root.outerHTML).toBe(
            '<article class="deal" data-id="7"><h3>A &amp; B</h3><img src="/x.png"><p>text</p></article>',
        );
        root.setAttribute('data-id', '"quoted"');
        expect(root.outerHTML.includes('data-id="&quot;quoted&quot;"')).toBe(true);
    });

    it('updates children via insertBefore, removeChild and textContent', () => {
        const document = createSsrDocument();
        const root = document.createElement('ul');
        const a = document.createElement('li');
        const b = document.createElement('li');
        const c = document.createElement('li');
        a.textContent = 'a';
        b.textContent = 'b';
        c.textContent = 'c';
        root.appendChild(a);
        root.appendChild(c);
        root.insertBefore(b, c);
        expect(root.children.length).toBe(3);
        expect(root.firstElementChild).toBe(a);
        expect(b.nextElementSibling).toBe(c);
        expect(c.previousElementSibling).toBe(b);
        root.removeChild(b);
        expect(root.innerHTML).toBe('<li>a</li><li>c</li>');
        root.textContent = 'plain';
        expect(root.innerHTML).toBe('plain');
        expect(root.children.length).toBe(0);
    });

    it('keeps classList, style and dataset in sync with attributes', () => {
        const document = createSsrDocument();
        const el = document.createElement('div');
        el.classList.add('a', 'b');
        expect(el.getAttribute('class')).toBe('a b');
        expect(el.classList.contains('b')).toBe(true);
        el.classList.toggle('b');
        el.classList.replace('a', 'c');
        expect(el.className).toBe('c');

        el.style.color = 'red';
        el.style.setProperty('font-size', '12px');
        expect(el.getAttribute('style')).toBe('color: red; font-size: 12px;');
        expect(el.style.getPropertyValue('font-size')).toBe('12px');
        el.style.color = '';
        expect(el.getAttribute('style')).toBe('font-size: 12px;');

        el.dataset.userId = '42';
        expect(el.getAttribute('data-user-id')).toBe('42');
        expect(el.dataset.userId).toBe('42');
    });

    it('matches selectors across combinators and collects descendants', () => {
        const document = createSsrDocument();
        document.body.innerHTML =
            '<section id="s"><ul class="list"><li class="row active">x</li><li class="row">y</li></ul><a href="/p">p</a></section>';
        expect(document.querySelector('#s .row.active').textContent).toBe('x');
        expect(document.querySelectorAll('ul > li.row').length).toBe(2);
        expect(document.querySelectorAll('*').length).toBeGreaterThanOrEqual(6);
        expect(document.querySelector('a[href^="/"]').textContent).toBe('p');
        expect(document.getElementById('s').classList.contains('missing')).toBe(false);
        expect(document.querySelector('li.row').closest('ul').className).toBe('list');
    });

    it('clones subtrees and supports fragments and comments', () => {
        const document = createSsrDocument();
        const source = document.createElement('div');
        source.innerHTML = '<span>a</span><!--note-->b';
        const clone = source.cloneNode(true);
        expect(clone.outerHTML).toBe('<div><span>a</span><!--note-->b</div>');
        clone.firstElementChild.textContent = 'changed';
        expect(source.firstElementChild.textContent).toBe('a');

        const fragment = document.createDocumentFragment();
        fragment.appendChild(document.createElement('i'));
        fragment.appendChild(document.createComment('c'));
        const host = document.createElement('p');
        host.appendChild(fragment);
        expect(host.innerHTML).toBe('<i></i><!--c-->');
    });

    it('installs the in-tree document without a window global', () => {
        expect(ensureSsrDocument()).toBe(true);
        expect(typeof globalThis.document.createElement).toBe('function');
        expect(typeof (globalThis as any).window).toBe('undefined');
        expect(ensureSsrDocument()).toBe(true);
    });

    it('supports custom elements with shadow roots and mutation observers', async () => {
        const document = createSsrDocument();
        const window = createSsrWindow(document);
        const HTMLElement = window.HTMLElement;
        const changes: string[] = [];
        const mutations: string[] = [];
        class SampleWidget extends HTMLElement {
            static observedAttributes = ['label'];
            root: any;
            observer: any;
            constructor() {
                super();
                this.root = this.attachShadow({ mode: 'open' });
                this.observer = new window.MutationObserver((records: any[]) => {
                    mutations.push(...records.map((record) => record.type));
                });
            }
            connectedCallback() {
                this.observer.observe(this, { childList: true, characterData: true, subtree: true });
                this.root.innerHTML = '<pre part="code"></pre>';
            }
            disconnectedCallback() {
                this.observer.disconnect();
            }
            attributeChangedCallback(name: string, oldValue: string | null, newValue: string | null) {
                changes.push(`${name}:${oldValue}->${newValue}`);
            }
        }
        window.customElements.define('sample-widget', SampleWidget);
        const element: any = document.createElement('sample-widget');
        element.setAttribute('label', 'a');
        element.textContent = 'hello';
        document.body.appendChild(element);
        expect(element.tagName).toBe('SAMPLE-WIDGET');
        expect(element.shadowRoot.innerHTML).toBe('<pre part="code"></pre>');
        expect(changes).toEqual(['label:null->a']);
        element.setAttribute('label', 'b');
        expect(changes).toEqual(['label:null->a', 'label:a->b']);
        element.textContent = 'changed';
        await Promise.resolve();
        expect(mutations.length).toBeGreaterThan(0);
    });
});
