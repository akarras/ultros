// Run with: node --test integration/topcoat-search.test.cjs
'use strict';

const { test } = require('node:test');
const assert = require('node:assert/strict');
const { readFileSync } = require('node:fs');
const { resolve } = require('node:path');

const searchSource = readFileSync(resolve(__dirname, '../ultros/static/workspace-search.js'), 'utf8');
const modPromise = import('data:text/javascript;base64,' + Buffer.from(searchSource).toString('base64'));

function makeSampleRawIndex() {
    return {
        v: 2,
        cats: [
            '',
            'Metal',
            'Stone',
            'BSM Lv. 16',
            'MIN Lv. 15',
            '120 Orange Crafters\' Scrip',
            'Medicine',
            'ALC Lv. 100',
            'Limsa Lominsa Lower Decks',
            'Analyzer',
            'Account',
            'Guide',
            'Currency',
            'Scrip sources',
        ],
        names: [
            'Bronze Ingot',
            'Iron Ingot',
            'Iron Ore',
            'Grade 3 Gemdraught of Strength',
            'Grade 3 Gemdraught of Dexterity',
            'Rarefied Claro Walnut Grinding Wheel',
            'Courtly Lover\'s Scepter',
            'Café Chair',
            'Retainer Fantasia',
        ],
        ids: [5056, 5057, 5111, 44162, 44163, 39871, 27958, 30001, 30002],
        mc: [1, 1, 2, 6, 6, -1, 1, 2, 2],
        r: [0, 100, 3, 1, 101, 3, 3, 35001, 7, 4, 35002, 7, 5, 35800, 3],
        vn: [1, 4, 2, 4],
        sc: [5, 5],
        other: [
            [0, 'Metal', '/items/category/48'],
            [1, 'Samurai (SAM)', '/items/jobset/SAM'],
            [2, 'Wolf Mark', '/currency-exchange/25', 25, 12],
            [3, 'Merchant & Mender', '/npc/1001234', 0, 8],
            [4, 'Orange Crafters\' Scrip', '/scrip-sources?scrip=OrangeCrafters', 41784, 13],
            [5, 'Flip Finder', '/flip-finder', 0, 9, 'flip cross world arbitrage deal'],
            [5, 'Shopping Lists', '/list', 0, 10, 'shopping list cart planner'],
            [6, 'Flip Finder', '/help/flip-finder', 0, 11],
        ],
    };
}

function makeFakeElement(tag, { id = '', className = '', dataset = {}, attrs = {}, hidden = false, value = '' } = {}) {
    const listeners = new Map();
    const children = [];
    const attributes = new Map(Object.entries(attrs));
    let _hidden = hidden;
    let _textContent = '';
    let _value = value;

    const el = {
        tagName: tag.toUpperCase(),
        localName: tag.toLowerCase(),
        id,
        className,
        dataset: { ...dataset },
        children,
        parentElement: null,
        tabIndex: 0,
        clicked: 0,
        get firstElementChild() { return children[0] || null; },
        get hidden() { return _hidden; },
        set hidden(v) { _hidden = Boolean(v); },
        get textContent() {
            return _textContent || children.map(c => c.textContent).join('');
        },
        set textContent(v) { _textContent = String(v); },
        get value() { return _value; },
        set value(v) { _value = String(v); },
        setAttribute(k, v) { attributes.set(k, String(v)); },
        getAttribute(k) { return attributes.has(k) ? attributes.get(k) : null; },
        hasAttribute(k) { return attributes.has(k); },
        removeAttribute(k) { attributes.delete(k); },
        append(...nodes) {
            for (const n of nodes) {
                if (n && typeof n === 'object') {
                    if (n.parentElement && n.parentElement !== el) n.remove();
                    n.parentElement = el;
                    children.push(n);
                }
            }
        },
        insertBefore(node, ref) {
            if (node.parentElement) {
                const oldIdx = node.parentElement.children.indexOf(node);
                if (oldIdx !== -1) node.parentElement.children.splice(oldIdx, 1);
            }
            node.parentElement = el;
            if (!ref) {
                children.push(node);
                return node;
            }
            const idx = children.indexOf(ref);
            if (idx === -1) children.push(node);
            else children.splice(idx, 0, node);
            return node;
        },
        replaceChildren(...nodes) {
            for (const c of children) c.parentElement = null;
            children.length = 0;
            el.append(...nodes);
        },
        remove() {
            if (!el.parentElement) return;
            const idx = el.parentElement.children.indexOf(el);
            if (idx !== -1) el.parentElement.children.splice(idx, 1);
            el.parentElement = null;
        },
        querySelector(sel) {
            if (sel === '#tc-suggestions') return el._suggestions || null;
            if (sel === '#tc-search-panel') return el._template || null;
            return null;
        },
        querySelectorAll(sel) {
            if (sel !== 'a[role=option]') return [];
            const out = [];
            const walk = node => {
                for (const c of node.children) {
                    if (c.localName === 'a' && c.getAttribute('role') === 'option') out.push(c);
                    walk(c);
                }
            };
            walk(el);
            return out;
        },
        scrollIntoView() {},
        click() { el.clicked += 1; },
        addEventListener(type, fn, opts) {
            if (opts?.signal?.aborted) return;
            if (!listeners.has(type)) listeners.set(type, new Set());
            const entry = { fn, once: Boolean(opts?.once) };
            listeners.get(type).add(entry);
            opts?.signal?.addEventListener('abort', () => listeners.get(type)?.delete(entry), { once: true });
        },
        dispatchEvent(event) {
            const set = listeners.get(event.type);
            if (!set) return;
            for (const entry of [...set]) {
                if (entry.once) set.delete(entry);
                entry.fn(event);
            }
        },
    };
    return el;
}

function withGlobals(overrides, fn) {
    const saved = new Map();
    for (const [k, v] of Object.entries(overrides)) {
        saved.set(k, Object.getOwnPropertyDescriptor(globalThis, k));
        Object.defineProperty(globalThis, k, { value: v, writable: true, configurable: true });
    }
    const restore = () => {
        for (const [k, desc] of saved) {
            if (desc) Object.defineProperty(globalThis, k, desc);
            else delete globalThis[k];
        }
    };
    try {
        const res = fn();
        return res && typeof res.then === 'function' ? res.finally(restore) : (restore(), res);
    } catch (err) {
        restore();
        throw err;
    }
}

test('searchIndex ranks items, prefixes, nudges, apostrophes, plurals, tools, and untradeable recipes', async () => {
    const { prepareIndex, searchIndex, localResult } = await modPromise;
    const index = prepareIndex(makeSampleRawIndex());
    assert.ok(index);

    // Exact item outranks its recipe.
    const iron = searchIndex(index, 'iron ingot');
    assert.equal(iron[0].url, '/item/5057');
    assert.equal(iron[1].url, '/recipe/101');

    // 3-letter prefix and multi-word prefix work immediately.
    assert.ok(searchIndex(index, 'iro').some(h => h.url === '/item/5057'));
    assert.equal(searchIndex(index, 'gra 3 gem str')[0].url, '/item/44162');

    // Type nudging lifts recipes and ventures over equally matching items.
    assert.equal(searchIndex(index, 'iron ingot recipe')[0].url, '/recipe/101');
    assert.equal(searchIndex(index, 'iron ore venture')[0].url, '/venture-analyzer?item=5111');

    // Real item names containing nudge words still win on exact title match.
    assert.equal(searchIndex(index, 'retainer fantasia')[0].url, '/item/30002');

    // Untradeable craftable items appear as recipes + scrip sources, never /item/.
    const rarefied = searchIndex(index, 'rarefied claro');
    assert.ok(rarefied.some(h => h.url === '/recipe/35800'));
    assert.ok(rarefied.some(h => h.url === '/scrip-sources?item=39871'));
    assert.ok(!rarefied.some(h => h.url.startsWith('/item/')));

    // Apostrophes, diacritics, plurals, NPCs with zone, jobs, and tools all match.
    assert.equal(searchIndex(index, "lover's scepter")[0].url, '/item/27958');
    assert.equal(searchIndex(index, 'lovers scepter')[0].url, '/item/27958');
    assert.equal(searchIndex(index, 'cafe chair')[0].url, '/item/30001');
    assert.equal(searchIndex(index, 'iron ingots')[0].url, '/item/5057');
    assert.equal(searchIndex(index, 'merchant limsa')[0].url, '/npc/1001234');
    assert.equal(searchIndex(index, 'sam')[0].url, '/items/jobset/SAM');
    assert.equal(searchIndex(index, 'flip')[0].url, '/flip-finder');
    assert.ok(searchIndex(index, 'arbitrage').some(h => h.url === '/flip-finder'));

    // Local URL guard rejects external, protocol-relative, and control characters.
    assert.equal(localResult('/item/5057'), true);
    for (const bad of ['https://evil.test/x', '//evil.test/x', '/\\evil', '/\n/item/1', '']) {
        assert.equal(localResult(bad), false, bad);
    }
});

test('local search keeps the dropdown open, reuses keyed DOM nodes, preserves valid selection, and clears stale selection before Enter', async () => {
    const { setup, resetIndexCache } = await modPromise;
    resetIndexCache();

    const raw = makeSampleRawIndex();
    const box = makeFakeElement('div', { id: 'tc-suggestions', hidden: true });
    const form = makeFakeElement('form');
    form._suggestions = box;
    const find = makeFakeElement('input', {
        id: 'tc-find',
        dataset: { searchIndex: '/static/search-index/testv1/en.json' },
    });
    find.form = form;
    const tools = makeFakeElement('div', { className: 'tc-tools', dataset: { viewer: '' } });

    const doc = makeFakeElement('document');
    doc.createElement = tag => makeFakeElement(tag);
    doc.querySelector = sel => (sel === '.tc-tools' ? tools : null);

    let fetchCount = 0;
    let remoteMounts = 0;
    const prefetched = [];

    await withGlobals({
        document: doc,
        fetch: async url => {
            fetchCount += 1;
            assert.equal(url, '/static/search-index/testv1/en.json');
            return { ok: true, redirected: false, json: async () => raw };
        },
        MutationObserver: class { observe() {} disconnect() {} },
    }, async () => {
        const controller = new AbortController();
        const download = fetch(find.dataset.searchIndex);
        const api = setup(find, async () => {
            remoteMounts += 1;
            return { mount() {}, send() {} };
        }, controller.signal, download, a => prefetched.push(a.getAttribute('href')));

        // The download started on focus, before the module resolved.
        await new Promise(r => setTimeout(r, 10));
        assert.equal(fetchCount, 1, 'Setup must join the index download');

        // Type 'iro' -> 'iron' -> 'iron i' -> 'iron ing' without ever hiding the box.
        api.search('iro');
        assert.equal(box.hidden, false);
        assert.equal(find.getAttribute('aria-expanded'), 'true');
        const ironNodeBefore = box.querySelectorAll('a[role=option]').find(a => a.getAttribute('href') === '/item/5057');
        assert.ok(ironNodeBefore, 'Iron Ingot must appear at 3 letters');
        assert.equal(ironNodeBefore.dataset.topcoatLink, 'intent', 'signed-out item gets intent link');

        // ArrowDown selects the first option; type 'iron i' where Iron Ingot is still valid.
        api.search('iron');
        assert.deepEqual(prefetched, [], 'Typing alone never prefetches a page');
        find.dispatchEvent({ type: 'keydown', key: 'ArrowDown', isComposing: false, preventDefault() {} });
        const selectedBefore = box.querySelectorAll('a[role=option]').find(a => a.getAttribute('aria-selected') === 'true');
        assert.ok(selectedBefore);
        const selectedHref = selectedBefore.getAttribute('href');
        assert.deepEqual(prefetched, [selectedHref], 'Keyboard intent warms only the selected destination');

        // Refining to 'iron i' keeps Iron Ingot DOM node intact and preserves selection if still present.
        api.search('iron i');
        assert.equal(box.hidden, false, 'dropdown must stay open while refining');
        const ironNodeAfter = box.querySelectorAll('a[role=option]').find(a => a.getAttribute('href') === '/item/5057');
        assert.strictEqual(ironNodeAfter, ironNodeBefore, 'keyed row DOM node must be reused without recreation');
        if (box.querySelectorAll('a[role=option]').some(a => a.getAttribute('href') === selectedHref)) {
            assert.equal(find.getAttribute('aria-activedescendant'), selectedBefore.id);
        }

        // Select Iron Ingot specifically, then type an extra letter 'x' ('ironx') that invalidates it,
        // and immediately press Enter: selection MUST be cleared synchronously so Enter does NOT click stale row.
        api.search('iron ingot');
        find.dispatchEvent({ type: 'keydown', key: 'ArrowDown', isComposing: false, preventDefault() {} });
        const picked = box.querySelectorAll('a[role=option]')[0];
        assert.equal(picked.getAttribute('href'), '/item/5057');
        assert.equal(picked.getAttribute('aria-selected'), 'true');

        api.search('ironx');
        assert.equal(find.hasAttribute('aria-activedescendant'), false, 'stale selection clears synchronously');
        assert.equal(box.dataset.stale, 'true', 'dimmed stale flag set while awaiting fuzzy fallback');
        find.dispatchEvent({ type: 'keydown', key: 'ArrowDown', isComposing: false, preventDefault() {} });
        assert.equal(find.hasAttribute('aria-activedescendant'), false, 'ArrowDown must not select dimmed stale options');
        let enterPrevented = false;
        find.dispatchEvent({
            type: 'keydown',
            key: 'Enter',
            isComposing: false,
            preventDefault() { enterPrevented = true; },
        });
        assert.equal(enterPrevented, false, 'Enter must fall through to native search submit when selection is invalidated');
        assert.equal(picked.clicked, 0, 'stale option must never be clicked on Enter');
        assert.deepEqual(prefetched, [selectedHref, '/item/5057'], 'Stale rows must not be prefetched');

        // Typing back to 'iron ingot' + ArrowDown + Enter clicks the active option synchronously.
        api.search('iron ingot');
        find.dispatchEvent({ type: 'keydown', key: 'ArrowDown', isComposing: false, preventDefault() {} });
        find.dispatchEvent({
            type: 'keydown',
            key: 'Enter',
            isComposing: false,
            preventDefault() { enterPrevented = true; },
        });
        assert.equal(enterPrevented, true);
        assert.equal(picked.clicked, 1);
        assert.equal(remoteMounts, 0, 'local hits must never load Topcoat runtime or mount remote shard');

        controller.abort();
    });
});

test('signed-in viewers preload results and cold index arrival never rug-pulls visible remote results', async () => {
    const { setup, resetIndexCache } = await modPromise;
    resetIndexCache();

    const raw = makeSampleRawIndex();
    const box = makeFakeElement('div', { id: 'tc-suggestions', hidden: true });
    const remoteInner = makeFakeElement('div');
    const tpl = { content: { cloneNode: () => remoteInner } };
    const form = makeFakeElement('form');
    form._suggestions = box;
    form._template = tpl;
    const find = makeFakeElement('input', {
        id: 'tc-find',
        dataset: { searchIndex: '/static/search-index/testv2/en.json' },
    });
    find.form = form;
    const tools = makeFakeElement('div', { className: 'tc-tools', dataset: { viewer: '42' } });

    const doc = makeFakeElement('document');
    doc.createElement = tag => makeFakeElement(tag);
    doc.querySelector = sel => (sel === '.tc-tools' ? tools : null);

    let resolveIndex;
    let observerCb = null;
    const sent = [];

    await withGlobals({
        document: doc,
        fetch: () => new Promise(resolve => {
            resolveIndex = () => resolve({ ok: true, redirected: false, json: async () => raw });
        }),
        MutationObserver: class {
            constructor(cb) { observerCb = cb; }
            observe() {}
            disconnect() {}
        },
    }, async () => {
        const controller = new AbortController();
        const api = setup(find, async () => ({
            mount() {},
            send(_panel, _event, value) {
                sent.push(value);
                if (value === 'iron') {
                    const hit = makeFakeElement('a', {
                        id: 'tc-remote-0',
                        dataset: { query: 'iron' },
                        attrs: { role: 'option', href: '/item/5057' },
                    });
                    remoteInner.replaceChildren(hit);
                    observerCb?.();
                }
            },
        }), controller.signal);

        // The index is still pending. Loading the module already used up
        // some or all of the debounce. Only send the latest input.
        const schedule = globalThis.setTimeout;
        let delay;
        withGlobals({setTimeout(fn, ms) {
            delay = ms;
            return schedule(fn, ms);
        }}, () => {
            api.search('ir');
            const full = delay;
            assert.ok(full > 0);
            api.search('iro', full / 2);
            assert.equal(delay, full / 2);
            api.search('iron', full + 1);
            assert.equal(delay, 0);
        });
        await new Promise(r => setTimeout(r, 10));
        assert.deepEqual(sent, ['iron']);
        assert.equal(box.hidden, false);
        const remotePane = box.children[1];
        const localPane = box.children[0];
        assert.equal(remotePane.hidden, false);
        assert.equal(localPane.hidden, true);

        // Now the cold index resolves while remote results are already visible:
        // must NOT rug-pull or swap the visible pane mid-thought!
        resolveIndex();
        await new Promise(r => setTimeout(r, 10));
        assert.equal(remotePane.hidden, false, 'cold index arrival must not swap visible remote results');
        assert.equal(localPane.hidden, true);

        // Next keystroke seamlessly switches to local index and keeps the preload policy.
        api.search('iron ingot');
        assert.equal(localPane.hidden, false);
        assert.equal(remotePane.hidden, true);
        const itemLink = localPane.querySelectorAll('a[role=option]').find(a => a.getAttribute('href') === '/item/5057');
        assert.equal(itemLink.dataset.topcoatLink, 'intent', 'signed-in users preload read-only pages too');
        const listLink = localPane.querySelectorAll('a[role=option]').find(a => a.getAttribute('href') === '/list');
        assert.equal(listLink, undefined);

        api.search('shopping');
        const shoppingLink = localPane.querySelectorAll('a[role=option]').find(a => a.getAttribute('href') === '/list');
        assert.ok(shoppingLink);
        assert.equal(shoppingLink.dataset.topcoatLink, undefined, 'account routes stay plain links');

        controller.abort();
    });
});

test('local search scans a 29,000-entry FFXIV-sized catalog in milliseconds', async () => {
    const { prepareIndex, searchIndex } = await modPromise;
    const raw = makeSampleRawIndex();
    const base = raw.names.length;
    for (let i = 0; i < 29000; i++) {
        raw.names.push(`Synthetic Material Tier ${i % 100} Variant ${i}`);
        raw.ids.push(100000 + i);
        raw.mc.push(1);
        raw.r.push(base + i, 200000 + i, 3);
    }
    const t0 = performance.now();
    const index = prepareIndex(raw);
    const prepMs = performance.now() - t0;

    const queries = ['iro', 'iron', 'iron ing', 'gra 3 gem', 'iron ingot recipe', 'flip', 'merchant limsa', 'rarefied', 'sam', 'zzznomatch'];
    const qStart = performance.now();
    for (const q of queries) searchIndex(index, q);
    const avgMs = (performance.now() - qStart) / queries.length;

    assert.ok(prepMs < 500, `prepareIndex took ${prepMs.toFixed(1)} ms`);
    assert.ok(avgMs < 25, `average query took ${avgMs.toFixed(2)} ms`);
});
