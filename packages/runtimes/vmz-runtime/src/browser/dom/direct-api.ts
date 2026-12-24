import { mergeClassParts, mergeStyleParts } from '../../shared/dom-attr-normalize.js';
import { HTML_HASH_ATTR, htmlDigest } from '../../shared/html-digest.js';
import type { BindingId, DirectInstance, PatchFn, TrackedPatchFn } from '../direct-api.types.js';
import { applyDirectHostBox, resolveDirectHostTag } from '../direct-host-box.js';
import type {
    ComponentCtor,
    EachCtx,
    PrecisionState,
    ReactiveEntry,
    ResumeAdoptCtx,
    TraceBuffer,
    VmzContainer,
    VmzDomElement,
    VmzDomNode,
} from '../dom-core.types.js';
import { createUnknownComponentElement } from '../unknown-component.js';
import { applyDomAttr, eventPropHandlerName } from './attributes.js';
import {
    createInstance,
    destroy,
    disposeDomTree,
    findOwnedDefaultSlotTarget,
    findOwnedNamedSlot,
    insertProjectedSlotNode,
    parkSlotNode,
    runDirectCreate,
    slotAnchorFor,
    stripFns,
} from './component.js';
import { isEventEntryStrategy, noteDomCreate, noteDomRemove, scheduleClientOn } from './lifecycle.js';
import { components, resolveComponent } from './registry.js';
import {
    beginEventFlush,
    endEventFlush,
    inferHandlerMethod,
    methodAllowsSyncEventFlush,
    registerBind,
    runDomEventHandler,
    runPatch,
    scheduleRefresh,
    unregisterBind,
} from '../reactivity/patch-scheduler.js';

let directPropBindSeq = 0;

const SVG_NS = 'http://www.w3.org/2000/svg';

/** Vue accepts a function or an array of functions for one handler slot. */
function normalizeHandlerList(value: unknown): Function[] {
    if (typeof value === 'function') return [value as Function];
    if (Array.isArray(value)) return value.filter((fn): fn is Function => typeof fn === 'function');
    return [];
}

/**
 * Nesting depth of inline `<svg>` subtrees during create/resume.
 *
 * Template emit creates every element through `api.el(tag)` and brackets each
 * subtree with `adoptEnter`/`adoptLeave`. Elements inside `<svg>` must be built
 * with `createElementNS`, otherwise the browser returns an HTMLUnknownElement:
 * attribute names lose their case (`viewBox` → `viewbox`) and the node lays out
 * at 0×0. Track the depth here so the generator stays namespace-agnostic.
 */
const nsStack: boolean[] = [];

function inSvgScope(): boolean {
    return nsStack.length > 0 && nsStack[nsStack.length - 1] === true;
}

function isSvgNode(node: unknown): boolean {
    if (!node || typeof node !== 'object') return false;
    const ns = (node as { namespaceURI?: string | null }).namespaceURI;
    if (ns === SVG_NS) return true;
    const tag = (node as { tagName?: string }).tagName;
    return tag != null && String(tag).toLowerCase() === 'svg' && ns == null;
}

/** Component display name for a ctor or registry key (`<component :is>` too). */
function componentDisplayName(nameOrCtor: unknown): string {
    if (typeof nameOrCtor === 'function') {
        const fn = nameOrCtor as { __vmzTag?: string; name?: string };
        return fn.__vmzTag || fn.name || 'Component';
    }
    return nameOrCtor == null ? 'Component' : String(nameOrCtor);
}

/**
 * Bind props into `host`, resolve the target component, create its child
 * instance and run its create. Shared by the static `component()` and the
 * `dynamicComponent()` remount path so both produce the same boundary.
 */
function mountDirectComponentHost(
    host: HTMLElement & { __vmzInst?: DirectInstance | null },
    hostInst: DirectInstance | null,
    name: string,
    nameOrCtor: unknown,
    props: Record<string, unknown> | undefined,
    client: string | null,
): VmzDomNode {
    const rawProps = (props || {}) as Record<string, unknown>;
    // `id` / `data-*` / `aria-*` are fallthrough attributes, not props: they
    // belong on the host element (the component boundary in VMZ).
    const hostAttrs = rawProps.__hostAttrs as Record<string, unknown> | undefined;
    if (hostAttrs) {
        for (const [k, v] of Object.entries(hostAttrs)) applyDomAttr(host, k, v);
    }

    const resolved: Record<string, unknown> = {};
    for (const [k, v] of Object.entries(rawProps)) {
        if (k === '__hostAttrs') continue;
        // Function props that already look like `onXxx` stay as handlers.
        // Component `@event` never arrives here (emit uses onComponentEvent).
        const onKey = typeof v === 'function' ? eventPropHandlerName(k) : null;
        if (onKey) resolved[onKey] = v;
        else if (typeof v === 'function') resolved[k] = (v as Function).call(hostInst);
        else resolved[k] = v;
    }
    if (client) {
        host.setAttribute('data-vmz-island', name);
        host.setAttribute('data-vmz-client', String(client));
        host.setAttribute('data-vmz-props', JSON.stringify(stripFns(resolved)));
        if (isEventEntryStrategy(String(client))) {
            host.setAttribute('data-vmz-entry', 'event');
        }
        // resume: resume on schedule; EventEntry may lazy-load chunk via __vmzLoadComponent.
        scheduleClientOn(host as HTMLElement, String(client), async () => {
            const Ctor = typeof nameOrCtor === 'function' ? nameOrCtor : await resolveComponent(name);
            if (!Ctor) {
                // Replace placeholder island with leaf error node (do not throw page).
                const err = createUnknownComponentElement(name, 'island');
                host.replaceWith(err);
                return;
            }
            const { resume } = await import('../resume/resume.js');
            await resume(Ctor, host, { props: resolved, state: {} });
        });
        return host;
    }
    // Static Ctor import path: use Function directly (no registry lookup).
    const Ctor = (typeof nameOrCtor === 'function' ? nameOrCtor : components[name]) as
        | ComponentCtor
        | undefined;
    if (!Ctor) {
        return createUnknownComponentElement(name, 'client');
    }
    // Inline chips use `display: contents` (`ui-direct-host-box`). Block surfaces
    // keep a real box (DataTable select timed out when defaulting everything).
    // A dynamic switch must reset the previous box before applying the new one.
    // Writing an empty declaration at all still materialized a `style` attribute
    // on hosts that never had one, so hydrate rewrote the SSR DOM for block
    // surfaces. Only inline chips (`display: contents`) have a box to reset.
    if (host.style && host.style.display === 'contents') host.style.removeProperty('display');
    applyDirectHostBox(host, name, Ctor);
    const child = createInstance(Ctor, resolved);
    if (!(Ctor.__vmzDirect && typeof Ctor.__vmzCreate === 'function')) {
        throw new Error(`vmz:dom direct component <${name}> requires __vmzCreate (rebuild child with Direct)`);
    }
    // Nested resume: keep parent `_resumeAdopt` so child reclaim parked SSR nodes.
    // Enter the host's private child pool so nested create cannot see uncle siblings.
    const adopt = directApi._resumeAdopt;
    const entered = adopt && typeof adopt.enter === 'function' ? adopt.enter(host) : false;
    // A child nested inside the parent's `v-for` must not feed the parent item
    // patch sink: those patches belong to the child instance (`this`) and the
    // parent's each replays them with the parent host, wiping child output.
    const prevItemPatches = directApi._itemPatches;
    directApi._itemPatches = null;
    let node;
    try {
        node = runDirectCreate(Ctor, child);
    } finally {
        directApi._itemPatches = prevItemPatches;
        if (entered && adopt && typeof adopt.leave === 'function') adopt.leave();
    }
    if (node) {
        // ifBlock/eachBlock roots are DocumentFragments: appendChild moves
        // children into `host` and empties the fragment. Keep a live Element
        // root so projectDefaultSlot can find `<slot>` (Button v-if/v-else).
        child.__vmzDomRoot = node.nodeType === 11 ? host : node;
        host.appendChild(node);
    }
    host.__vmzInst = child;
    if (typeof child.onMount === 'function') {
        const pending = Promise.resolve().then(() => {
            if (!child.__vmzDestroyed) return child.onMount();
        });
        const bag = (hostInst as any).__vmzPendingChildMounts || ((hostInst as any).__vmzPendingChildMounts = []);
        bag.push(pending);
    }
    return host;
}

export const directApi = {
    _inst: null as DirectInstance | null,
    _branchBinds: null as Array<{ deps: string[]; fn: PatchFn; bindingId?: BindingId }> | null,
    _itemPatches: null as PatchFn[] | null,
    _eachCtx: null as EachCtx | null,
    _resumeAdopt: null as ResumeAdoptCtx | null,
    el(tag, key ?) {
        const name = tag || 'div';
        const svg = inSvgScope() || name === 'svg';
        const rowKey = key == null ? null : key;
        if (directApi._resumeAdopt) return directApi._resumeAdopt.el(name, svg, rowKey);
        noteDomCreate();
        const node = svg ? document.createElementNS(SVG_NS, name) : document.createElement(name);
        // Row keys live as expandos on the live DOM (the clone kernel does the same)
        // and as `data-vmz-key` in SSR output for resume reclamation.
        if (rowKey != null) (node as any).__vmzKey = rowKey;
        return node;
    },
    elNS(ns, tag) {
        if (directApi._resumeAdopt && typeof directApi._resumeAdopt.elNS === 'function') {
            return directApi._resumeAdopt.elNS(ns, tag);
        }
        noteDomCreate();
        return document.createElementNS(ns || SVG_NS, tag || 'g');
    },
    text(value) {
        if (directApi._resumeAdopt) return directApi._resumeAdopt.text(value);
        noteDomCreate();
        return document.createTextNode(value == null ? '' : String(value));
    },
    /**
     * Emitted `v-html` write. Resume parks the SSR children of a reclaimed host,
     * so the live `innerHTML` is still empty when the first patch runs. SSR stamps
     * `HTML_HASH_ATTR` with the digest of the exact payload string it wrote: a
     * matching digest proves the parked subtree is the same payload, so adopt
     * moves it back and no text is ever re-parsed. A different digest writes the
     * new payload and refreshes the marker for later identical runs.
     */
    html(el, value) {
        let next: string;
        if (value == null) {
            // `null` is "this create has no payload yet", not "the payload is
            // empty": a resumed host may still own the SSR payload, so hand the
            // parked subtree back instead of clearing the server's markup. After
            // the resume pass ends `_resumeAdopt` is gone and a null patch
            // clears the host like Vue's `v-html` does.
            const adopt = directApi._resumeAdopt;
            if (adopt && typeof adopt.keepHtml === 'function' && adopt.keepHtml(el as Element)) return;
            // Already holding the SSR payload from an earlier null create: the
            // create and its tracked patch both pass null, and only a real payload
            // (or a host without one) may release the server's markup.
            if ((el as { __vmzHtmlKeep?: boolean }).__vmzHtmlKeep) return;
            next = '';
        } else {
            (el as { __vmzHtmlKeep?: boolean }).__vmzHtmlKeep = false;
            next = String(value);
        }
        const digest = htmlDigest(next);
        const adopt = directApi._resumeAdopt;
        if (adopt && typeof adopt.reclaimHtml === 'function' && adopt.reclaimHtml(el as Element, digest)) return;
        // The browser serializer expands self-closing tags (`<path/>` becomes
        // `<path></path>`), so `innerHTML` never equals the generated string for
        // SVG payloads. Compare the payload digest instead: an equal stamp means
        // this host already holds exactly this payload, so a repeated patch must
        // keep the live nodes (identity, focus, and `ResizeObserver` targets).
        if (typeof el.getAttribute === 'function' && el.getAttribute(HTML_HASH_ATTR) === digest) return;
        if (el.innerHTML !== next) el.innerHTML = next;
        if (typeof el.setAttribute === 'function') (el as Element).setAttribute(HTML_HASH_ATTR, digest);
    },

    nsScopeDepth() {
        return nsStack.length;
    },
    rewindNsScope(depth) {
        const target = Math.max(0, Number(depth) || 0);
        while (nsStack.length > target) nsStack.pop();
    },
    adoptEnter(node) {
        nsStack.push(isSvgNode(node));
        const adopt = directApi._resumeAdopt;
        if (adopt && typeof adopt.enter === 'function') {
            const ok = adopt.enter(node);
            if (ok) adopt._enterBalance = (adopt._enterBalance || 0) + 1;
            return ok;
        }
        return false;
    },
    adoptEnterSlot(hostEl, name) {
        nsStack.push(isSvgNode(hostEl));
        const adopt = directApi._resumeAdopt;
        if (adopt && typeof adopt.enterSlot === 'function') {
            const ok = adopt.enterSlot(hostEl, name);
            if (ok) adopt._enterBalance = (adopt._enterBalance || 0) + 1;
            return ok;
        }
        return false;
    },
    adoptLeave() {
        nsStack.pop();
        const adopt = directApi._resumeAdopt;
        // Emit always pairs leave after enter; if enter failed (fresh node, no
        // pool), do not pop ??unbalanced leave previously stole parent scopes
        // and projected siblings into nested Button slots.
        if (!adopt || typeof adopt.leave !== 'function') return;
        if ((adopt._enterBalance || 0) <= 0) return;
        adopt._enterBalance -= 1;
        adopt.leave();
    },
    frag() {
        noteDomCreate();
        return document.createDocumentFragment();
    },
    /**
     * Multi-root `<template v-for>` row. Resume narrows adoption to the SSR
     * marker pair for this key; a key with no pair gets an empty scope so a new
     * row can never steal nodes that belong to another key.
     */
    fragRow(key ?) {
        const adopt = directApi._resumeAdopt;
        if (adopt && typeof adopt.rowStart === 'function') adopt.rowStart(key);
        return directApi.frag();
    },
    rowEnd() {
        const adopt = directApi._resumeAdopt;
        if (adopt && typeof adopt.rowEnd === 'function') adopt.rowEnd();
    },
    comment(value) {
        noteDomCreate();
        return document.createComment(value == null ? '' : String(value));
    },
    insertBefore(parent, node, ref) {
        if (!parent || node == null) return;
        parent.insertBefore(node, ref);
    },
    removeNode(node) {
        if (!node || !node.parentNode) return;
        noteDomRemove();
        node.remove();
    },
    /**
     * Register a generated per-binding patch (0.2.0). No generic get/cf interpreter.
     */
    trackPatch(inst, deps, patch, bindingId = null) {
        if (typeof patch !== 'function') return;
        // Keyed-each removal unregisters with `bindingId = null` because the
        // generated loop only stored the dependency list. Remember the id on
        // the function so removal can also drop it from the shared binding's
        // patch list; otherwise every destroyed row stays registered forever.
        (patch as TrackedPatchFn).__vmzBindingId = bindingId;
        if (directApi._branchBinds) {
            directApi._branchBinds.push({ deps: deps || [], fn: patch, bindingId });
            try {
                patch.call(inst);
            } catch (err) {
                console.error('vmz:dom trackPatch branch', err);
            }
            return;
        }
        if (directApi._itemPatches) {
            patch.__vmzItemLocal = true;
            if (!directApi._itemPatches.includes(patch)) {
                directApi._itemPatches.push(patch);
            }
            if (directApi._eachCtx) {
                directApi._eachCtx.noteItemBind(bindingId, deps || [], patch);
            }
            // Also register on the instance so outer field writes (`selected` in
            // `selected === item.id`) wake item patches — keyed-each only re-runs
            // create/apply on list deps, not host fields referenced inside items.
            registerBind(inst, deps || [], patch, bindingId);
            try {
                patch.call(inst);
            } catch (err) {
                console.error('vmz:dom trackPatch item', err);
            }
            return;
        }
        registerBind(inst, deps || [], patch, bindingId);
        try {
            runPatch(inst, patch, (deps && deps[0]) || null, bindingId ?? null);
        } catch (err) {
            console.error('vmz:dom trackPatch', err);
        }
    },
    untrackPatch(inst, deps, patch, bindingId = null) {
        if (typeof patch !== 'function') return;
        const tracked = patch as TrackedPatchFn;
        const effectiveId = bindingId ?? tracked.__vmzBindingId ?? null;
        unregisterBind(inst, deps || [], patch, effectiveId);
    },
    disposeTree(root) {
        disposeDomTree(root);
    },
    attr(el, name, value) {
        // `v-pre`: the authored pair goes out untouched — no `className` → `class`
        // rewrite, no class/style merge, no property special-casing.
        if ((el as VmzDomElement).__vmzVerbatim) {
            if (value == null || value === false) el.removeAttribute(name);
            else el.setAttribute(name, value === true ? '' : String(value));
            return;
        }
        applyDomAttr(el, name, value);
    },
    mergeClass(...parts) {
        return mergeClassParts(...parts);
    },
    mergeStyle(...parts) {
        return mergeStyleParts(...parts);
    },
    on(el, type, handler, options ?) {
        // options: { capture?: boolean; passive?: boolean; once?: boolean }
        const listenerOpts = options && (options.capture || options.passive || options.once)
            ? { capture: !!options.capture, passive: !!options.passive, once: !!options.once }
            : undefined;
        const inst = directApi._inst;
        if (directApi._eachCtx && typeof handler === 'function') {
            const bag = el.__vmzEvt || (el.__vmzEvt = Object.create(null));
            const methodHint = inferHandlerMethod(handler);
            const listener = (ev: Event) => {
                if (type === 'submit' && ev && typeof (ev as SubmitEvent).preventDefault === 'function') {
                    (ev as SubmitEvent).preventDefault();
                }
                if (methodHint && methodAllowsSyncEventFlush(inst, methodHint)) {
                    runDomEventHandler(inst, methodHint, () => {
                        const m = inst[methodHint];
                        if (typeof m === 'function') return m.call(inst, ev);
                        return handler.call(inst, ev);
                    });
                    return;
                }
                runDomEventHandler(inst, methodHint, () => handler.call(inst, ev));
            };
            bag[type] = listener;
            directApi._eachCtx.needDelegate(type);
            el.addEventListener(type, listener, listenerOpts);
            return;
        }
        // Infer once at bind time ??never Function#toString on the click hot path.
        const methodHint = typeof handler === 'function' ? inferHandlerMethod(handler) : null;
        if (methodHint && methodAllowsSyncEventFlush(inst, methodHint)) {
            // Direct method bind: skip arrow wrapper + nested handler.call.
            el.addEventListener(type, (ev) => {
                if (type === 'submit' && ev && typeof ev.preventDefault === 'function') {
                    ev.preventDefault();
                }
                runDomEventHandler(inst, methodHint, () => {
                    const m = inst[methodHint];
                    if (typeof m === 'function') return m.call(inst, ev);
                    return handler.call(inst, ev);
                });
            }, listenerOpts);
            return;
        }
        el.addEventListener(type, (ev) => {
            // Belt-and-suspenders: form submit must not navigate before handler runs.
            if (type === 'submit' && ev && typeof ev.preventDefault === 'function') {
                ev.preventDefault();
            }
            if (typeof handler === 'function') {
                runDomEventHandler(inst, methodHint, () => handler.call(inst, ev));
            }
        }, listenerOpts);
    },
    /**
     * Bind a named instance method (no arrow / Function#toString).
     * Learns `skipFlush` after a sync invocation that schedules no dirty work
     * (stride / transpose self-apply DOM).
     */
    onMethod(el, type, methodName, opts) {
        // opts: { skipFlush?: boolean; capture?: boolean; passive?: boolean; once?: boolean }
        const listenerOpts = opts && (opts.capture || opts.passive || opts.once)
            ? { capture: !!opts.capture, passive: !!opts.passive, once: !!opts.once }
            : undefined;
        // Prefer each-block owner: item create often runs during flush when `_inst` is unset.
        const eachOwner = directApi._eachCtx && directApi._eachCtx.inst;
        const inst = eachOwner || directApi._inst;
        if (!inst) return;
        let skipFlush = !!(opts && opts.skipFlush);
        const invoke = (ev) => {
            if (type === 'submit' && ev && typeof ev.preventDefault === 'function') {
                ev.preventDefault();
            }
            const m = inst[methodName];
            if (typeof m !== 'function') return;
            if (skipFlush) {
                m.call(inst, ev);
                return;
            }
            beginEventFlush(inst);
            try {
                m.call(inst, ev);
            } finally {
                const scheduled = !!inst.__vmzFlushScheduled;
                endEventFlush(inst);
                // Barrier-owned methods (stride/transpose) never schedule ??skip frame next time.
                if (!scheduled && methodAllowsSyncEventFlush(inst, methodName)) {
                    skipFlush = true;
                }
            }
        };
        if (directApi._eachCtx) {
            const bag = el.__vmzEvt || (el.__vmzEvt = Object.create(null));
            const listener = (ev: Event) => invoke(ev);
            bag[type] = listener;
            directApi._eachCtx.needDelegate(type);
            el.addEventListener(type, listener, listenerOpts);
            return;
        }
        el.addEventListener(type, (ev) => invoke(ev), listenerOpts);
    },
    /**
     * Specialized single-field attr bind (0.1.29): compile-time field name, no generic get closure in artifact.
     */
    specFieldAttr(inst, bindingId, fieldName, el, name) {
        directApi.trackPatch(
            inst,
            [fieldName],
            function specFieldAttrPatch() {
                const raw = this[fieldName];
                if (name === 'class' || name === 'className') {
                    const s = mergeClassParts(raw);
                    if (s) el.setAttribute('class', s);
                    else if (el.hasAttribute('class')) el.removeAttribute('class');
                } else if (name === 'style') {
                    const s = mergeStyleParts(raw);
                    if (s) el.setAttribute('style', s);
                    else if (el.hasAttribute('style')) el.removeAttribute('style');
                } else {
                    applyDomAttr(el, name, raw);
                }
            },
            bindingId,
        );
    },
    /**
     * Specialized single-field text bind (0.1.29): compile-time field name in generated artifact.
     */
    specFieldText(inst, bindingId, fieldName, textNode) {
        directApi.trackPatch(
            inst,
            [fieldName],
            function specFieldTextPatch() {
                textNode.textContent = String(this[fieldName] ?? '');
            },
            bindingId,
        );
    },
    setHtml(el, value) {
        el.innerHTML = value == null ? '' : String(value);
    },
    /**
     * Vue `v-text` — sets `textContent`, escaping all HTML (unlike `setHtml`).
     * Overrides any existing children on the element. Static create-time path;
     * reactive bindings use {@link bindText}.
     */
    setText(el, value) {
        el.textContent = value == null ? '' : String(value);
    },
    /**
     * Vue `v-show` — toggles `style.display` between empty string (visible,
     * original CSS wins) and `'none'`.  Element stays in the DOM tree (unlike
     * `v-if`).  Used for static-show values; reactive bindings emit inline
     * patches in {@link trackPatch}.
     */
    setShow(el, condition) {
        el.style.display = condition ? '' : 'none';
    },
    bindHtml(inst, bindingId, deps, get, el) {
        directApi.trackPatch(
            inst,
            deps || [],
            function bindHtmlPatch() {
                let raw;
                try {
                    raw = get.call(inst);
                } catch {
                    raw = null;
                }
                // Same payload contract as the emitted `v-html` call: digest
                // matching and resume adoption must not be bypassed here.
                directApi.html(el, raw);
            },
            bindingId,
        );
    },
    /**
     * Reactive `v-text` textContent binding — mirrors {@link bindHtml} but
     * writes `textContent` (HTML-escaped, safe).
     */
    bindText(inst, bindingId, deps, get, el) {
        directApi.trackPatch(
            inst,
            deps || [],
            function bindTextPatch() {
                let raw;
                try {
                    raw = get.call(inst);
                } catch {
                    raw = '';
                }
                el.textContent = raw == null ? '' : String(raw);
            },
            bindingId,
        );
    },
    /**
     * Nested component (sync Direct child or island schedule).
     */
    component(hostInst, nameOrCtor, props, client, key ?) {
        const name = componentDisplayName(nameOrCtor);
        let host = null;
        if (directApi._resumeAdopt && typeof directApi._resumeAdopt.componentHost === 'function') {
            host = directApi._resumeAdopt.componentHost(name, key);
        }
        if (!host) {
            noteDomCreate();
            host = document.createElement(resolveDirectHostTag(name, nameOrCtor));
            host.setAttribute('data-vmz', name);
        }
        if (key != null) (host as any).__vmzKey = key;
        return mountDirectComponentHost(host, hostInst, name, nameOrCtor, props as Record<string, unknown> | undefined, client);
    },
    /**
     * `<component :is>` boundary. The host element is stable, the child instance
     * is torn down and rebuilt whenever the evaluated `is` value changes. Props
     * are re-evaluated per mount so the new type starts from current values, and
     * the child listener bag is carried over so `@event` handlers keep working.
     */
    dynamicComponent(hostInst, bindingId, deps, getCtor, getProps, key ?) {
        const resolve = () => {
            try {
                return getCtor.call(hostInst);
            } catch {
                return null;
            }
        };
        const initial = resolve();
        const name = componentDisplayName(initial);
        let host = null;
        if (directApi._resumeAdopt && typeof directApi._resumeAdopt.componentHost === 'function') {
            host = directApi._resumeAdopt.componentHost(name, key);
        }
        if (!host) {
            noteDomCreate();
            host = document.createElement(resolveDirectHostTag(name, initial));
            host.setAttribute('data-vmz', name);
        }
        if (key != null) (host as any).__vmzKey = key;
        let current = initial;
        const render = (next) => {
            const old = host.__vmzInst;
            let listeners = null;
            if (old) {
                listeners = old.__vmzComponentListeners || null;
                destroy(old);
                host.__vmzInst = null;
            }
            while (host.firstChild) host.removeChild(host.firstChild);
            current = next;
            const nextName = componentDisplayName(next);
            host.setAttribute('data-vmz', nextName);
            if (!next) return;
            const Ctor = typeof next === 'function' ? next : components[nextName];
            if (!Ctor) return;
            let props = {};
            try {
                props = getProps.call(hostInst) || {};
            } catch {
                props = {};
            }
            mountDirectComponentHost(host, hostInst, nextName, Ctor, props, null);
            const child = host.__vmzInst;
            if (listeners && child) child.__vmzComponentListeners = listeners;
        };
        render(initial);
        directApi.trackPatch(hostInst, deps || [], function __vmzDynamicComponentPatch() {
            const next = resolve();
            if (next === current) return;
            render(next);
        }, bindingId);
        return host;
    },
    /**
     * Subscribe to a child component event (`@submit` ??event name `submit`).
     * Orthogonal to function props (`:on-submit` ??prop `onSubmit`).
     */
    onComponentEvent(hostEl, eventName, handler) {
        const child = hostEl && hostEl.__vmzInst;
        if (!child || typeof eventName !== 'string' || !eventName) return;
        if (typeof handler !== 'function') return;
        const bag = child.__vmzComponentListeners || (child.__vmzComponentListeners = Object.create(null));
        const list = bag[eventName] || (bag[eventName] = []);
        list.push(handler);
    },
    /**
     * Keep nested Direct child props live with parent field writes.
     */
    bindComponentProp(hostInst, hostEl, propName, deps, get) {
        if (hostEl && hostEl.__vmzPropBindSeq == null) {
            hostEl.__vmzPropBindSeq = ++directPropBindSeq;
        }
        const seq = hostEl && hostEl.__vmzPropBindSeq != null ? hostEl.__vmzPropBindSeq : ++directPropBindSeq;
        const bindingId = `pc:${seq}:${propName}`;
        directApi.trackPatch(
            hostInst,
            deps || [],
            function bindComponentPropPatch() {
                let raw;
                try {
                    raw = get.call(hostInst);
                } catch {
                    raw = null;
                }
                const child = hostEl && hostEl.__vmzInst;
                if (!child || child.__vmzDestroyed) return;
                if (typeof propName !== 'string' || !propName || propName.startsWith('#')) return;
                child[propName] = raw;
                if (typeof child.__vmzOnParentProp === 'function') {
                    try {
                        child.__vmzOnParentProp(propName, raw);
                    } catch (err) {
                        console.error('vmz:dom __vmzOnParentProp', err);
                    }
                }
                scheduleRefresh(child, { type: 'replace', root: propName });
            },
            bindingId,
        );
    },
    /**
     * Object form of `bindComponentProp`: spread every key of the patch-time object
     * across the child props and clear props whose keys disappear from the object.
     */
    bindComponentProps(hostInst, hostEl, slot, deps, get) {
        if (hostEl && hostEl.__vmzPropBindSeq == null) {
            hostEl.__vmzPropBindSeq = ++directPropBindSeq;
        }
        const seq = hostEl && hostEl.__vmzPropBindSeq != null ? hostEl.__vmzPropBindSeq : ++directPropBindSeq;
        const bindingId = `pc:${seq}:*${slot || 'obj'}`;
        const seen: Record<string, unknown> = Object.create(null);
        directApi.trackPatch(
            hostInst,
            deps || [],
            function bindComponentPropsPatch() {
                let raw: unknown;
                try {
                    raw = get.call(hostInst);
                } catch {
                    raw = null;
                }
                const child = hostEl && hostEl.__vmzInst;
                if (!child || child.__vmzDestroyed) return;
                const next: Record<string, unknown> = Object.create(null);
                if (raw && typeof raw === 'object') {
                    for (const key of Object.keys(raw as Record<string, unknown>)) {
                        if (!key || key.startsWith('#')) continue;
                        next[key] = (raw as Record<string, unknown>)[key];
                    }
                }
                const notify = (key: string, value: unknown) => {
                    child[key] = value;
                    if (typeof child.__vmzOnParentProp === 'function') {
                        try {
                            child.__vmzOnParentProp(key, value);
                        } catch (err) {
                            console.error('vmz:dom __vmzOnParentProp', err);
                        }
                    }
                    scheduleRefresh(child, { type: 'replace', root: key });
                };
                for (const key of Object.keys(seen)) {
                    if (key in next) continue;
                    delete seen[key];
                    notify(key, undefined);
                }
                for (const key of Object.keys(next)) {
                    const value = next[key];
                    const had = key in seen;
                    const prev = seen[key];
                    seen[key] = value;
                    // Create-time `...api.spreadProps()` already delivered identical
                    // values, so an unchanged first pass must not schedule a refresh.
                    if (had && Object.is(prev, value)) continue;
                    if (!had && Object.is((child as Record<string, unknown>)[key], value)) continue;
                    notify(key, value);
                }
            },
            bindingId,
        );
    },
    /**
     * Object form of `onComponentEvent`: diff event names per call site and detach
     * listeners whose keys disappear. No global `off` semantics — the bag entry
     * belongs to this call site only.
     */
    bindComponentEvents(hostInst, hostEl, slot, deps, get) {
        if (hostEl && hostEl.__vmzPropBindSeq == null) {
            hostEl.__vmzPropBindSeq = ++directPropBindSeq;
        }
        const seq = hostEl && hostEl.__vmzPropBindSeq != null ? hostEl.__vmzPropBindSeq : ++directPropBindSeq;
        const attached: Record<
            string,
            { handlers: Function[]; wrapper: (...args: unknown[]) => void }
        > = Object.create(null);
        directApi.trackPatch(
            hostInst,
            deps || [],
            function bindComponentEventsPatch() {
                let raw: unknown;
                try {
                    raw = get.call(hostInst);
                } catch {
                    raw = null;
                }
                const child = hostEl && hostEl.__vmzInst;
                if (!child || child.__vmzDestroyed) return;
                const next: Record<string, Function[]> = Object.create(null);
                if (raw && typeof raw === 'object') {
                    for (const key of Object.keys(raw as Record<string, unknown>)) {
                        if (!key || key.startsWith('#')) continue;
                        const list = normalizeHandlerList((raw as Record<string, unknown>)[key]);
                        if (list.length) next[key] = list;
                    }
                }
                const bag =
                    child.__vmzComponentListeners ||
                    (child.__vmzComponentListeners = Object.create(null));
                for (const key of Object.keys(attached)) {
                    if (key in next) continue;
                    const rec = attached[key];
                    delete attached[key];
                    const list = bag[key];
                    if (!Array.isArray(list)) continue;
                    const index = list.indexOf(rec.wrapper);
                    if (index >= 0) list.splice(index, 1);
                    if (!list.length) delete bag[key];
                }
                for (const key of Object.keys(next)) {
                    const handlers = next[key];
                    const rec = attached[key];
                    if (rec) {
                        rec.handlers = handlers;
                        continue;
                    }
                    const created = { handlers, wrapper: null as unknown as (...args: unknown[]) => void };
                    created.wrapper = (...args: unknown[]) => {
                        for (const fn of created.handlers) fn(...args);
                    };
                    (bag[key] || (bag[key] = [])).push(created.wrapper);
                    attached[key] = created;
                }
            },
            `pcev:${seq}:${slot || 'obj'}`,
        );
    },
    /**
     * `v-bind="obj"` / `v-on="obj"` listeners scoped to one call site.
     *
     * `mode: 'bind'` reads `onXxx` keys out of a bind object, `mode: 'on'` reads
     * event names directly. Vue lowercases element listener names, so both modes
     * normalize before touching `addEventListener`.
     */
    bindObjectListeners(el, slot, source, inst, mode) {
        if (!el || !slot) return;
        const bag = el.__vmzObjEvt || (el.__vmzObjEvt = Object.create(null));
        const state = bag[slot] || (bag[slot] = { types: Object.create(null) });
        const prev = state.types;
        const next: Record<string, Function[]> = Object.create(null);
        if (source && typeof source === 'object') {
            for (const key of Object.keys(source as Record<string, unknown>)) {
                let type: string;
                if (mode === 'bind') {
                    if (!/^on[A-Z]/.test(key)) continue;
                    type = key.slice(2).toLowerCase();
                } else {
                    type = String(key).toLowerCase();
                }
                const list = normalizeHandlerList((source as Record<string, unknown>)[key]);
                if (type && list.length) next[type] = list;
            }
        }
        for (const type of Object.keys(prev)) {
            if (type in next) continue;
            el.removeEventListener(type, prev[type].wrapper);
            delete prev[type];
        }
        for (const type of Object.keys(next)) {
            const handlers = next[type];
            const rec = prev[type];
            if (rec) {
                rec.handlers = handlers;
                continue;
            }
            const created = { handlers, wrapper: null as unknown as EventListener };
            created.wrapper = (ev: Event) => {
                if (type === 'submit' && ev && typeof ev.preventDefault === 'function') {
                    ev.preventDefault();
                }
                runDomEventHandler(inst || null, null, () => {
                    for (const fn of created.handlers) fn.call(inst || null, ev);
                });
            };
            prev[type] = created;
            el.addEventListener(type, created.wrapper);
        }
    },
    /**
     * Filter a `v-bind="obj"` source down to bindable keys before it reaches
     * component props (`#slot` markers belong to the compiler, not the child).
     */
    spreadProps(source) {
        const out: Record<string, unknown> = Object.create(null);
        if (source && typeof source === 'object') {
            for (const key of Object.keys(source as Record<string, unknown>)) {
                if (!key || key.startsWith('#')) continue;
                out[key] = (source as Record<string, unknown>)[key];
            }
        }
        return out;
    },
    /**
     * Project parent children into nested Direct component default `<slot>`.
     * Uses {@link findOwnedDefaultSlot} so nested Button/Link slots are not stolen.
     */
    projectDefaultSlot(hostEl, node) {
        if (!hostEl || node == null) return;
        const child = hostEl.__vmzInst;
        let root = (child && child.__vmzDomRoot) || hostEl;
        // Emptied DocumentFragment after append must not receive slot kids.
        if (!root || root.nodeType !== 1) root = hostEl;

        const target = root && root.nodeType === 1 ? findOwnedDefaultSlotTarget(root) : null;
        if (target && target.parentNode) {
            hostEl.__vmzSlotAnchor = insertProjectedSlotNode(target, node);
            return;
        }
        // The `<slot>` was already replaced by an earlier projected child, so this
        // call appends after the last one instead of re-searching for a slot.
        const anchor = hostEl.__vmzSlotAnchor;
        if (anchor && anchor.parentNode) {
            const nextAnchor = slotAnchorFor(node);
            anchor.parentNode.insertBefore(node, anchor.nextSibling);
            hostEl.__vmzSlotAnchor = nextAnchor;
            return;
        }
        // Component slot may live inside an unmounted `v-if` branch (closed overlay,
        // loading skeleton). Parking the child until the slot appears keeps it out of
        // the component root, where it would otherwise leak into the rendered page.
        parkSlotNode(hostEl, node);
    },
    /**
     * Project parent children into a nested Direct component's `<slot name="…">`.
     *
     * Named projections are name-only (scope-slot values are not passed yet). The
     * outlet search stops at nested component hosts, so a `header` projection never
     * steals a nested Button's own named slot. A name with no outlet parks under that
     * name — it must not fall through into the default slot.
     */
    projectNamedSlot(hostEl, name, node) {
        if (!hostEl || node == null) return;
        const key = name == null ? '' : String(name);
        if (!key || key === 'default') {
            directApi.projectDefaultSlot(hostEl, node);
            return;
        }
        const child = hostEl.__vmzInst;
        let root = (child && child.__vmzDomRoot) || hostEl;
        if (!root || root.nodeType !== 1) root = hostEl;
        const target = root && root.nodeType === 1 ? findOwnedNamedSlot(root, key) : null;
        if (target && target.parentNode) {
            const anchors = hostEl.__vmzNamedSlotAnchor || (hostEl.__vmzNamedSlotAnchor = new Map());
            anchors.set(key, insertProjectedSlotNode(target, node));
            return;
        }
        // The named `<slot>` was replaced by an earlier projected child: append after
        // the last one for the same name instead of re-searching.
        const anchors = hostEl.__vmzNamedSlotAnchor;
        const anchor = anchors && anchors.get(key);
        if (anchor && anchor.parentNode) {
            anchors.set(key, slotAnchorFor(node));
            anchor.parentNode.insertBefore(node, anchor.nextSibling);
            return;
        }
        parkSlotNode(hostEl, node, key);
    },
};
