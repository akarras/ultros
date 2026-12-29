// Run with: node --test integration/topcoat-workspace-perf.test.cjs
'use strict';

const { test } = require('node:test');
const assert = require('node:assert/strict');
const { readFileSync } = require('node:fs');
const { resolve } = require('node:path');

const readStatic = name => readFileSync(resolve(__dirname, '../ultros/static', name), 'utf8');

function asDataUrl(source, tag = '') {
    const suffix = tag ? `\n//# sourceURL=${tag}\n` : '';
    return 'data:text/javascript;base64,' + Buffer.from(source + suffix).toString('base64');
}

function makeFakeElement(tag, { id = '', className = '', dataset = {}, attrs = {}, hidden = false, value = '', checked = false, open = false, textContent = '' } = {}) {
    const listeners = new Map();
    const children = [];
    const attributes = new Map(Object.entries(attrs));
    const classSet = new Set(className ? className.split(/\s+/).filter(Boolean) : []);
    const styleProps = new Map();
    let _hidden = hidden;
    let _textContent = textContent;
    let _value = value;
    let _checked = checked;
    let _open = open;

    const el = {
        tagName: tag.toUpperCase(),
        localName: tag.toLowerCase(),
        id,
        dataset: { ...dataset },
        children,
        parentElement: null,
        isConnected: true,
        open: _open,
        get hidden() { return _hidden; },
        set hidden(v) { _hidden = Boolean(v); },
        get textContent() { return _textContent; },
        set textContent(v) { _textContent = String(v); },
        get value() { return _value; },
        set value(v) { _value = String(v); },
        get checked() { return _checked; },
        set checked(v) { _checked = Boolean(v); },
        get className() { return [...classSet].join(' '); },
        set className(v) {
            classSet.clear();
            for (const c of String(v).split(/\s+/).filter(Boolean)) classSet.add(c);
        },
        classList: {
            add: (...cs) => cs.forEach(c => classSet.add(c)),
            remove: (...cs) => cs.forEach(c => classSet.delete(c)),
            contains: c => classSet.has(c),
            toggle: (c, force) => {
                const next = force === undefined ? !classSet.has(c) : Boolean(force);
                if (next) classSet.add(c); else classSet.delete(c);
                return next;
            },
        },
        style: {
            _minWidth: '',
            get minWidth() { return this._minWidth; },
            set minWidth(v) { this._minWidth = v; el._onStyleWrite?.('minWidth', v); },
            setProperty: (k, v) => { styleProps.set(k, v); el._onStyleWrite?.(k, v); },
            getPropertyValue: k => styleProps.get(k) || '',
            left: '',
            top: '',
        },
        setAttribute(k, v) { attributes.set(k, String(v)); },
        getAttribute(k) { return attributes.has(k) ? attributes.get(k) : null; },
        hasAttribute(k) { return attributes.has(k); },
        removeAttribute(k) { attributes.delete(k); },
        append(...nodes) {
            for (const n of nodes) {
                if (n && typeof n === 'object') n.parentElement = el;
                children.push(n);
            }
            el._onDomWrite?.('append');
        },
        prepend(...nodes) {
            for (const n of nodes) {
                if (n && typeof n === 'object') n.parentElement = el;
            }
            children.unshift(...nodes);
            el._onDomWrite?.('prepend');
        },
        before() { el._onDomWrite?.('before'); },
        insertBefore(node) {
            if (node && typeof node === 'object') node.parentElement = el;
            children.push(node);
        },
        replaceChildren(...nodes) {
            children.length = 0;
            for (const n of nodes) {
                if (n && typeof n === 'object') n.parentElement = el;
                children.push(n);
            }
            el._onDomWrite?.('replaceChildren');
        },
        replaceWith(next) { el._replacedWith = next; },
        remove() { el._removed = true; el.isConnected = false; },
        contains(other) {
            if (other === el) return true;
            return children.some(c => c && typeof c === 'object' && c.contains?.(other));
        },
        matches() { return false; },
        closest() { return null; },
        querySelector() { return null; },
        querySelectorAll() { return []; },
        focus() { el._focused = true; },
        select() {},
        blur() {},
        showModal() { el.open = true; el._showModalCalls = (el._showModalCalls || 0) + 1; },
        close() {
            el.open = false;
            el.dispatchEvent({ type: 'close', target: el, currentTarget: el });
        },
        scrollIntoView() {},
        addEventListener(type, fn, opts) {
            if (opts?.signal?.aborted) return;
            if (!listeners.has(type)) listeners.set(type, new Set());
            const entry = { fn, once: Boolean(opts?.once) };
            listeners.get(type).add(entry);
            opts?.signal?.addEventListener('abort', () => listeners.get(type)?.delete(entry), { once: true });
        },
        removeEventListener(type, fn) {
            const set = listeners.get(type);
            if (!set) return;
            for (const entry of set) if (entry.fn === fn) set.delete(entry);
        },
        dispatchEvent(event) {
            const set = listeners.get(event.type);
            if (!set) return;
            for (const entry of [...set]) {
                if (entry.once) set.delete(entry);
                entry.fn(event);
            }
        },
        listenerCount(type) {
            return listeners.get(type)?.size || 0;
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
        if (res && typeof res.then === 'function') {
            return res.finally(restore);
        }
        restore();
        return res;
    } catch (err) {
        restore();
        throw err;
    }
}

async function liveFixture() {
    const sockets = [];
    class FakeWS {
        static OPEN = 1;
        static CLOSED = 3;
        constructor(url) {
            this.url = String(url);
            this.readyState = FakeWS.OPEN;
            this.sent = [];
            sockets.push(this);
        }
        send(data) { this.sent.push(JSON.parse(data)); }
        close() { this.readyState = FakeWS.CLOSED; }
    }

    const windowTarget = makeFakeElement('window');
    const docTarget = makeFakeElement('document');
    docTarget.hidden = false;
    docTarget.activeElement = null;

    const mockRuntimeUrl = asDataUrl(
        'export const snapshot = (...args) => globalThis.__liveTestSnapshot(...args);',
        'mock-runtime-live'
    );
    const liveSrc = readStatic('workspace-live.js');
    const replaced = liveSrc.replace(
        "import('./workspace-runtime.js'+new URL(import.meta.url).search)",
        `import(${JSON.stringify(mockRuntimeUrl)})`
    );
    assert.notEqual(replaced, liveSrc, 'workspace-live.js runtime import pattern must match');

    const live = await import(asDataUrl(replaced, 'workspace-live-test'));
    return { ...live, FakeWS, sockets, windowTarget, docTarget };
}

test('retainer uploads refresh an empty dashboard and keep watching after the last item disappears', async t => {
    const {watchRetainers, FakeWS, sockets, windowTarget, docTarget} = await liveFixture();
    const viewer = '900000000000000101';
    const owner = {SubscribeRetainers:{subscription_id:2, expected_user_id:viewer}};
    const market = {AddSubscribe:{subscription_id:1, msg_type:'Listings', filter:{Items:[8]}}};
    const report = (tracked, price) => makeFakeElement('section', {
        id:'tc-retainer-report', textContent:price || '',
        dataset:{tracked:String(tracked), subscription:price ? JSON.stringify(market) : ''}
    });
    const initial = report(false);
    const controls = makeFakeElement('div', {hidden:true});
    const status = makeFakeElement('span');
    const nodes = {
        '#tc-retainer-report':initial, '#tc-retainer-controls':controls,
        '.tc-tools':{dataset:{viewer}}, '.tc-live':{dataset:{report:'/market-beta/retainers/listings/report'}},
        '#tc-live-status':status, '#tc-live-toggle':makeFakeElement('button')
    };
    const page = new AbortController();
    const calls = [];
    let next = initial;
    t.mock.timers.enable({apis:['setTimeout','Date']});
    await withGlobals({
        window:Object.assign(windowTarget,{WebSocket:FakeWS}), WebSocket:FakeWS,
        document:docTarget, navigator:{onLine:true},
        location:new URL('https://ultros.invalid/retainers/listings?sort=value'),
        __liveTestSnapshot:async (...args)=>{
            calls.push(args.slice(0,3));
            return {innerHTML:JSON.stringify([next.dataset,next.textContent]), firstElementChild:next};
        }
    }, async ()=>{
        const message = data=>sockets.at(-1).onmessage({data:JSON.stringify(data)});
        const connect = expected=>{
            const ws = sockets.at(-1);
            ws.onopen();
            assert.deepEqual(ws.sent,expected);
            message({Subscribed:{subscription_id:2}});
            if (expected.length===2) {
                assert.equal(status.textContent,'Connecting…');
                message({Subscribed:{subscription_id:1}});
            }
            assert.equal(status.textContent,'Live');
        };
        const flush = async ()=>{
            t.mock.timers.tick(3000);
            await new Promise(resolve=>setImmediate(resolve));
        };
        watchRetainers({one:sel=>nodes[sel],enhanceCopy(){},signal:page.signal});
        connect([owner]);
        next = report(false);
        await flush();
        assert.deepEqual(calls,[['tc-seller-update','/market-beta/retainers/listings/report?sort=value',viewer]]);
        const empty = next;
        next = report(true,'100');
        message({Stale:{subscription_id:2}});
        message({Stale:{subscription_id:2}});
        await flush();
        assert.equal(calls.length,2);
        assert.equal(empty._replacedWith,next);
        assert.equal(controls.hidden,false);
        assert.equal(sockets[0].readyState,FakeWS.CLOSED);
        connect([owner,market]);
        // A second upload during resubscription must be picked up without
        // waiting for an unrelated public price change.
        const first = next;
        next = report(true,'90');
        await flush();
        assert.equal(first._replacedWith,next);
        const repriced = next;
        next = report(true);
        message({Stale:{subscription_id:2}});
        await flush();
        assert.equal(repriced._replacedWith,next);
        connect([owner]);
        message({SubscriptionEvent:{subscription_id:2,event:{Error:{message:'sign in'}}}});
        assert.match(status.textContent,/Account changed/);
        assert.equal(sockets.at(-1).readyState,FakeWS.CLOSED);
        page.abort();
    });
});

test('workspace-live watchItem caches innerHTML reads and aborts previous chart signal on refresh and page abort', async () => {
    const {watchItem, FakeWS, sockets, windowTarget, docTarget} = await liveFixture();
    const snapshotQueue = [];

    const controls = makeFakeElement('div', { id: 'tc-watch', dataset: { filter: '{"Items":[5057]}', recent: 'true' } });
    const status = makeFakeElement('span', { id: 'tc-live-status' });
    const toggle = makeFakeElement('button', { id: 'tc-live-toggle' });
    const statsEl = makeFakeElement('dl', { className: 'tc-stats' });
    statsEl.innerHTML = '<dd>100</dd>';
    const overview = makeFakeElement('section', { id: 'overview', dataset: { item: '5057', scope: 'Gilgamesh' } });
    const table = makeFakeElement('section', { id: 'listings' });
    const depthEl = makeFakeElement('div', { id: 'tc-market-depth' });
    depthEl.innerHTML = 'depth-1';
    const updatedEl = makeFakeElement('time', { id: 'tc-updated' });
    let currentChart = makeFakeElement('section', { id: 'tc-market-series' });
    currentChart.replaceWith = next => { currentChart = next; };

    const domMap = {
        '#tc-watch': controls,
        '#tc-live-status': status,
        '#tc-live-toggle': toggle,
        '#overview': overview,
        '#listings': table,
        '#tc-updated': updatedEl,
        '#tc-market-depth': depthEl,
    };
    const one = (sel, root) => {
        if (!root || root === docTarget) {
            if (sel === '#tc-market-series') return currentChart;
            if (sel === '#overview .tc-stats:focus-within' || sel === '#tc-real-prices:popover-open' || sel === '#tc-market-series:focus-within') return null;
            return domMap[sel] || null;
        }
        if (root === overview && sel === '.tc-stats') return statsEl;
        if (root === table && (sel === '.tc-scroll' || sel === 'nav.tc-links')) return null;
        if (root._bySelector) return root._bySelector[sel] || null;
        return null;
    };
    const all = () => [];

    const exploreCalls = [];
    const exploreChart = (_one, _all, chartNode, sig) => {
        exploreCalls.push({ chartNode, signal: sig });
    };

    const makeFragment = (bookHtml, chartHtml, reads) => {
        const nextListings = makeFakeElement('section', { id: 'listings' });
        Object.defineProperty(nextListings, 'innerHTML', {
            get() { reads.book += 1; return bookHtml; },
        });
        const nextChart = makeFakeElement('section', { id: 'tc-market-series' });
        Object.defineProperty(nextChart, 'innerHTML', {
            get() { reads.chart += 1; return chartHtml; },
        });
        nextChart.replaceWith = next => { currentChart = next; };
        const nextStats = makeFakeElement('dl', { className: 'tc-stats' });
        nextStats.innerHTML = '<dd>100</dd>';
        const nextSummary = makeFakeElement('section', { id: 'overview', dataset: { item: '5057', scope: 'Gilgamesh' } });
        nextSummary._bySelector = { '.tc-stats': nextStats };
        const nextDepth = makeFakeElement('div', { id: 'tc-market-depth' });
        nextDepth.innerHTML = 'depth-1';
        const nextStamp = makeFakeElement('time', { id: 'tc-updated', textContent: 'now', dataset: { freshness: 'live' } });
        // The stamp is a sentence with a time element inside.
        nextStamp.childNodes = [makeFakeElement('time', { textContent: 'just now' })];
        return {
            _bySelector: {
                '#overview': nextSummary,
                '#listings': nextListings,
                '#tc-market-depth': nextDepth,
                '#tc-market-series': nextChart,
                '#tc-updated': nextStamp,
            },
        };
    };

    // Use immediate timers so watchMarkets's 600ms coalesce fires right away in tests.
    const origSetTimeout = globalThis.setTimeout;
    const origClearTimeout = globalThis.clearTimeout;
    const pendingTimers = new Map();
    let timerId = 1;

    await withGlobals({
        window: Object.assign(windowTarget, {
            WebSocket: FakeWS,
            getSelection: () => null,
        }),
        WebSocket: FakeWS,
        document: docTarget,
        navigator: { onLine: true },
        location: new URL('https://ultros.invalid/item/Gilgamesh/5057'),
        CSS: { supports: () => false },
        __liveTestSnapshot: async () => snapshotQueue.shift(),
        setTimeout: (fn, ms) => {
            const id = timerId++;
            if (ms <= 2500) pendingTimers.set(id, fn);
            return id;
        },
        clearTimeout: id => pendingTimers.delete(id),
    }, async () => {
        const flushTimers = async () => {
            const fns = [...pendingTimers.values()];
            pendingTimers.clear();
            for (const fn of fns) fn();
            await new Promise(r => origSetTimeout(r, 0));
            await new Promise(r => origSetTimeout(r, 0));
        };

        const pageController = new AbortController();
        watchItem({ one, all, exploreChart, remember: () => {}, signal: pageController.signal });
        assert.equal(sockets.length, 1);
        const ws = sockets[0];
        ws.onopen();

        // First live update: both listings and chart change.
        const reads1 = { book: 0, chart: 0 };
        snapshotQueue.push(makeFragment('<tr>1</tr>', '<svg>v1</svg>', reads1));
        ws.onmessage({ data: JSON.stringify({ Subscribed: { subscription_id: 1 } }) });
        ws.onmessage({ data: JSON.stringify({ Subscribed: { subscription_id: 2 } }) });
        await flushTimers();

        assert.equal(reads1.book, 1, 'next.innerHTML should be read once, not twice');
        assert.equal(reads1.chart, 1, 'chart.innerHTML should be read once, not twice');
        assert.equal(updatedEl.children[0].textContent, 'just now', 'the age of the prices follows the new snapshot');
        assert.equal(exploreCalls.length, 1);
        const firstSignal = exploreCalls[0].signal;
        assert.ok(firstSignal instanceof AbortSignal, 'exploreChart must receive an AbortSignal');
        assert.equal(firstSignal.aborted, false);

        // Second live update with new chart HTML: first chart's signal MUST be aborted before replacing!
        const reads2 = { book: 0, chart: 0 };
        snapshotQueue.push(makeFragment('<tr>2</tr>', '<svg>v2</svg>', reads2));
        ws.onmessage({ data: JSON.stringify({ SubscriptionEvent: { subscription_id: 2, event: { Sales: {} } } }) });
        await flushTimers();

        assert.equal(reads2.book, 1);
        assert.equal(reads2.chart, 1);
        assert.equal(firstSignal.aborted, true, 'previous chart AbortSignal must abort on chart replacement');
        assert.equal(exploreCalls.length, 2);
        const secondSignal = exploreCalls[1].signal;
        assert.ok(secondSignal instanceof AbortSignal);
        assert.notEqual(secondSignal, firstSignal);
        assert.equal(secondSignal.aborted, false);

        // Third live update with identical chart HTML: keep existing chart + signal alive.
        const reads3 = { book: 0, chart: 0 };
        snapshotQueue.push(makeFragment('<tr>3</tr>', '<svg>v2</svg>', reads3));
        ws.onmessage({ data: JSON.stringify({ SubscriptionEvent: { subscription_id: 2, event: { Sales: {} } } }) });
        await flushTimers();

        assert.equal(exploreCalls.length, 2, 'unchanged chart must not re-run exploreChart');
        assert.equal(secondSignal.aborted, false);

        // Page navigation abort must also abort the latest live chart's signal.
        pageController.abort();
        assert.equal(secondSignal.aborted, true, 'page abort must abort active live chart signal');
        origClearTimeout(0);
    });
});

test('workspace.js appearance avoids getComputedStyle on unchanged boot, preserves an explicit link policy, and lazily builds mobile nav', async () => {
    const css = readStatic('workspace-foundation.css');
    const wsSource = readStatic('workspace.js');

    // Verify THEME_BG matches every palette's --palette-page-dark and --palette-page-light in CSS.
    const cssPalettes = [...css.matchAll(/\[data-palette=([a-z-]+)\][^{]*\{[^}]*--palette-page-dark:\s*(#[0-9a-f]+);\s*--palette-page-light:\s*(#[0-9a-f]+);/g)];
    assert.ok(cssPalettes.length >= 12, 'Expected at least 12 palettes in workspace-foundation.css');
    for (const [, name, dark, light] of cssPalettes) {
        assert.ok(wsSource.includes(dark) && wsSource.includes(light), `THEME_BG must include ${name} colors ${dark}/${light}`);
    }

    let computedStyleCalls = 0;
    let rafCalls = 0;
    let datasetWrites = 0;
    const rawDataset = { theme: 'dark', palette: 'ultros' };
    const trackedDataset = new Proxy(rawDataset, {
        set(target, prop, value) {
            datasetWrites += 1;
            target[prop] = value;
            return true;
        },
    });

    const find = makeFakeElement('input', { id: 'tc-find' });
    find.form = makeFakeElement('form');
    const runtimeLink = makeFakeElement('link', { id: 'tc-runtime' });
    const page = makeFakeElement('div', { id: 'tc-page' });
    const tools = makeFakeElement('div', { className: 'tc-tools', dataset: { viewer: '812741005137620000' } });
    const dock = makeFakeElement('details', { className: 'tc-dock', open: false });
    const appearanceMenu = makeFakeElement('details', { id: 'tc-appearance', hidden: true });
    const modeSelect = makeFakeElement('select', { id: 'tc-theme-mode', value: 'dark' });
    const paletteSelect = makeFakeElement('select', { id: 'tc-theme-palette', value: 'ultros' });
    const themeMeta = { content: '#100c19' };

    const brandLink = makeFakeElement('a', { dataset: { topcoatLink: 'never' } });
    const mobileItemsLink = makeFakeElement('a', { dataset: { topcoatLink: 'never' } });
    const mobileMenuBtn = makeFakeElement('button');
    const shell = makeFakeElement('div', { className: 'app-shell' });
    const aside = makeFakeElement('aside', { className: 'side-nav' });
    const mainEl = makeFakeElement('main');
    shell.append(aside, mainEl);
    const createdTags = [];

    const docTarget = makeFakeElement('document');
    docTarget.readyState = 'complete';
    docTarget.cookie = 'theme_mode=dark; theme_palette=ultros';
    docTarget.documentElement = { dataset: trackedDataset };
    docTarget.createElement = tag => {
        createdTags.push(tag);
        return makeFakeElement(tag);
    };
    docTarget.querySelector = sel => {
        const map = {
            '#tc-find': find,
            '#tc-runtime': runtimeLink,
            '#tc-page': page,
            '.tc-tools': tools,
            '.tc-dock': dock,
            '#tc-appearance': appearanceMenu,
            '#tc-theme-mode': modeSelect,
            '#tc-theme-palette': paletteSelect,
            'meta[name="theme-color"]': themeMeta,
            '.app-shell': shell,
            '.side-nav': aside,
            '.mobile-bar button': mobileMenuBtn,
            'main': mainEl,
        };
        return map[sel] || null;
    };
    docTarget.querySelectorAll = sel => {
        if (sel === '.side-nav-brand-link[href="/"], .mobile-bar a[href="/items"]') return [brandLink, mobileItemsLink];
        return [];
    };
    shell.querySelector = sel => (sel === '.side-nav' ? aside : sel === 'main' ? mainEl : null);
    aside.querySelector = () => null;
    find.form.querySelector = () => null;

    const mql = () => ({ matches: true, addEventListener: () => {} });
    const windowTarget = makeFakeElement('window');

    await withGlobals({
        window: windowTarget,
        document: docTarget,
        location: new URL('https://ultros.invalid/items'),
        navigator: {},
        localStorage: { getItem: () => null, setItem: () => {} },
        matchMedia: mql,
        getComputedStyle: () => {
            computedStyleCalls += 1;
            return { getPropertyValue: () => '#100c19' };
        },
        requestAnimationFrame: () => { rafCalls += 1; return 1; },
        cancelAnimationFrame: () => {},
        addEventListener: windowTarget.addEventListener.bind(windowTarget),
        removeEventListener: windowTarget.removeEventListener.bind(windowTarget),
    }, async () => {
        await import(asDataUrl(wsSource, 'workspace-boot-signed-in'));
        // Allow #tc-runtime import fallback to settle and invoke enhance().
        await new Promise(r => setTimeout(r, 20));

        assert.equal(appearanceMenu.hidden, false, '#tc-appearance must be revealed so enhancedAt fires');
        assert.equal(computedStyleCalls, 0, 'appearance() must not call getComputedStyle on unchanged boot');
        assert.equal(rafCalls, 0, 'appearance() must not schedule rAF when palette is in THEME_BG');
        assert.equal(datasetWrites, 0, 'appearance() must not rewrite unchanged dataset.theme/palette');
        assert.equal(brandLink.dataset.topcoatLink, 'never', 'an explicit policy on the brand link must stay');
        assert.equal(mobileItemsLink.dataset.topcoatLink, 'never', 'an explicit policy on the mobile items link must stay');

        // Mobile nav dialog must NOT be created eagerly on boot.
        assert.equal(createdTags.includes('dialog'), false, 'tc-mobile-nav dialog must not be created eagerly');
        assert.equal(mobileMenuBtn.getAttribute('aria-controls'), 'tc-mobile-nav');
        assert.equal(mobileMenuBtn.getAttribute('aria-haspopup'), 'dialog');

        // First tap lazily creates and opens the drawer.
        mobileMenuBtn.dispatchEvent({ type: 'click', target: mobileMenuBtn, currentTarget: mobileMenuBtn });
        assert.equal(createdTags.filter(t => t === 'dialog').length, 1, 'first click lazily creates tc-mobile-nav dialog');
        const drawer = shell.children.find(c => c.id === 'tc-mobile-nav');
        assert.ok(drawer, 'drawer appended to .app-shell on first tap');
        assert.equal(drawer._showModalCalls, 1);

        // User theme change updates dataset and meta[name="theme-color"] from THEME_BG without getComputedStyle.
        modeSelect.value = 'light';
        paletteSelect.value = 'limsa';
        appearanceMenu.dispatchEvent({ type: 'change', target: paletteSelect, currentTarget: appearanceMenu });
        assert.equal(rawDataset.theme, 'light');
        assert.equal(rawDataset.palette, 'limsa');
        assert.equal(themeMeta.content, '#f3f9fa');
        assert.equal(computedStyleCalls, 0, 'known palette switches must not force getComputedStyle');

        // Unknown palette falls back to rAF + getComputedStyle on user change (never sync).
        paletteSelect.value = 'future-palette';
        appearanceMenu.dispatchEvent({ type: 'change', target: paletteSelect, currentTarget: appearanceMenu });
        assert.equal(computedStyleCalls, 0, 'unknown palette fallback must defer getComputedStyle to rAF');
        assert.equal(rafCalls, 1, 'unknown palette change schedules rAF fallback');
    });
});

test('workspace.js sets intent on fallback shell links and never overwrites an explicit policy', async () => {
    const wsSource = readStatic('workspace.js');
    const find = makeFakeElement('input', { id: 'tc-find' });
    find.form = makeFakeElement('form');
    const runtimeLink = makeFakeElement('link', { id: 'tc-runtime' });
    const page = makeFakeElement('div', { id: 'tc-page' });
    const tools = makeFakeElement('div', { className: 'tc-tools', dataset: { viewer: '' } });
    const dock = makeFakeElement('details', { className: 'tc-dock', open: false });
    const brandLink = makeFakeElement('a', { dataset: {} });
    const mobileItemsLink = makeFakeElement('a', { dataset: {} });
    const shell = makeFakeElement('div', { className: 'app-shell' });
    const aside = makeFakeElement('aside', { className: 'side-nav' });
    shell.append(aside);
    shell.querySelector = sel => (sel === '.side-nav' ? aside : null);
    aside.querySelector = () => null;
    find.form.querySelector = () => null;

    const docTarget = makeFakeElement('document');
    docTarget.readyState = 'complete';
    docTarget.cookie = '';
    docTarget.documentElement = { dataset: { theme: 'dark', palette: 'ultros' } };
    docTarget.querySelector = sel => ({
        '#tc-find': find,
        '#tc-runtime': runtimeLink,
        '#tc-page': page,
        '.tc-tools': tools,
        '.tc-dock': dock,
        '.app-shell': shell,
        '.side-nav': aside,
    }[sel] || null);
    docTarget.querySelectorAll = sel =>
        sel === '.side-nav-brand-link[href="/"], .mobile-bar a[href="/items"]' ? [brandLink, mobileItemsLink] : [];

    const windowTarget = makeFakeElement('window');
    await withGlobals({
        window: windowTarget,
        document: docTarget,
        location: new URL('https://ultros.invalid/items'),
        navigator: {},
        localStorage: { getItem: () => null, setItem: () => {} },
        matchMedia: () => ({ matches: true, addEventListener: () => {} }),
        addEventListener: windowTarget.addEventListener.bind(windowTarget),
        removeEventListener: windowTarget.removeEventListener.bind(windowTarget),
    }, async () => {
        await import(asDataUrl(wsSource, 'workspace-boot-signed-out'));
        await new Promise(r => setTimeout(r, 20));
        assert.equal(brandLink.dataset.topcoatLink, 'intent');
        assert.equal(mobileItemsLink.dataset.topcoatLink, 'intent');
    });
});

test('workspace-inbox keeps signed-in WS and unread count across Topcoat soft-nav re-enhancement', async () => {
    const sockets = [];
    class FakeWS {
        static OPEN = 1;
        static CLOSED = 3;
        constructor(url) {
            this.url = String(url);
            this.readyState = FakeWS.OPEN;
            this.sent = [];
            this.closed = false;
            sockets.push(this);
            queueMicrotask(() => this.onopen?.());
        }
        send(data) { this.sent.push(JSON.parse(data)); }
        close() { this.closed = true; this.readyState = FakeWS.CLOSED; }
    }

    const windowTarget = makeFakeElement('window');
    const docTarget = makeFakeElement('document');
    docTarget.hidden = false;

    let countCalls = 0;
    let nextResponse = [3, true];
    const state = async () => ({
        notificationCount: async viewer => {
            countCalls += 1;
            return nextResponse.map ? [...nextResponse] : nextResponse;
        },
    });

    const { notifications } = await import(asDataUrl(readStatic('workspace-inbox.js'), 'workspace-inbox-test'));

    await withGlobals({
        window: windowTarget,
        WebSocket: FakeWS,
        document: docTarget,
        navigator: { onLine: true },
        location: new URL('https://ultros.invalid/items'),
        addEventListener: windowTarget.addEventListener.bind(windowTarget),
        removeEventListener: windowTarget.removeEventListener.bind(windowTarget),
    }, async () => {
        const badges1 = [makeFakeElement('span', { dataset: { badge: 'true' } })];
        const nav1 = new AbortController();
        const makeCtx = (viewer, badges, signal, alertsPage = null) => ({
            one: sel => (sel === '#tc-alerts' ? alertsPage : sel === '#tc-alert-message' ? alertsPage?._msg : null),
            all: sel => (sel === '[data-badge]' ? badges : []),
            el: (tag, text, cls) => makeFakeElement(tag, { textContent: text, className: cls }),
            link: (href, text) => makeFakeElement('a', { textContent: text, attrs: { href } }),
            viewer,
            read: () => [],
            revision: '?v=test',
            state,
            signal,
        });

        // Initial page load for signed-in viewer '42'.
        notifications(makeCtx('42', badges1, nav1.signal));
        await new Promise(r => setTimeout(r, 15));

        assert.equal(countCalls, 1, 'initial load calls notificationCount once');
        assert.equal(sockets.length, 1, 'initial load opens one inbox WebSocket');
        assert.equal(sockets[0].closed, false);
        assert.deepEqual(sockets[0].sent[0], {
            SubscribeNotifications: { subscription_id: 1, expected_user_id: '42' },
        });
        assert.equal(badges1[0].textContent, '3');
        assert.equal(badges1[0].getAttribute('aria-label'), '3 unread notifications');

        // Soft navigation: old page signal aborts, DOM morphs fresh empty badges, notifications() re-runs.
        nav1.abort();
        assert.equal(sockets[0].closed, false, 'soft-nav page abort must NOT close live inbox WebSocket');

        const badges2 = [
            makeFakeElement('span', { dataset: { badge: 'true' } }),
            makeFakeElement('span', { dataset: { badge: 'true' } }),
        ];
        const nav2 = new AbortController();
        notifications(makeCtx('42', badges2, nav2.signal));
        await new Promise(r => setTimeout(r, 15));

        assert.equal(countCalls, 1, 'soft-nav must NOT re-POST /market-beta/notification-count');
        assert.equal(sockets.length, 1, 'soft-nav must NOT open a second WebSocket');
        assert.equal(sockets[0].closed, false);
        assert.equal(badges2[0].textContent, '3', 'newly morphed badge must be repainted from cached unread count');
        assert.equal(badges2[1].textContent, '3');
        assert.equal(badges2[0].getAttribute('aria-label'), '3 unread notifications');

        // BFCache pagehide suspends socket; pageshow wakes and restores it.
        windowTarget.dispatchEvent({ type: 'pagehide', persisted: true });
        assert.equal(sockets[0].closed, true, 'persisted pagehide must suspend WS');
        windowTarget.dispatchEvent({ type: 'pageshow', persisted: true });
        await new Promise(r => setTimeout(r, 15));
        assert.equal(sockets.length, 2, 'pageshow must reconnect suspended WS');

        // Viewer change tears down previous viewer's socket and starts fresh.
        const badges3 = [makeFakeElement('span', { dataset: { badge: 'true' } })];
        nextResponse = [1, true];
        const nav3 = new AbortController();
        notifications(makeCtx('99', badges3, nav3.signal));
        await new Promise(r => setTimeout(r, 15));
        assert.equal(sockets[1].closed, true, 'viewer change must close prior viewer WS');
        assert.equal(sockets.length, 3);
        assert.equal(badges3[0].textContent, '1');

        // count === 'changed' tears down WS and resets badge; same-viewer soft-nav stays stopped.
        nextResponse = ['changed', false];
        docTarget.dispatchEvent({ type: 'visibilitychange' });
        await new Promise(r => setTimeout(r, 15));
        assert.equal(sockets[2].closed, true, "count === 'changed' must close WS");
        assert.equal(badges3[0].textContent, '');
        assert.equal(badges3[0].hasAttribute('aria-label'), false);
        const callsAfterChanged = countCalls;
        notifications(makeCtx('99', badges3, new AbortController().signal));
        await new Promise(r => setTimeout(r, 15));
        assert.equal(countCalls, callsAfterChanged, "stopped session after 'changed' must not re-POST on soft-nav");
        assert.equal(sockets.length, 3);

        // Non-persisted pagehide tears down active session.
        nextResponse = [2, true];
        notifications(makeCtx('100', [makeFakeElement('span', { dataset: { badge: 'true' } })], new AbortController().signal));
        await new Promise(r => setTimeout(r, 15));
        assert.equal(sockets.length, 4);
        assert.equal(sockets[3].closed, false);
        windowTarget.dispatchEvent({ type: 'pagehide', persisted: false });
        assert.equal(sockets[3].closed, true, 'non-persisted pagehide must tear down WS');
    });
});

test('workspace-tables avoids rule.checkVisibility forced reflows during setupTables', async () => {
    const { setupTables } = await import(asDataUrl(readStatic('workspace-tables.js'), 'workspace-tables-test'));
    let checkVisibilityCalls = 0;

    const drawer = makeFakeElement('details', { id: 'tc-column-filters', open: false });
    const rule = makeFakeElement('form', { id: 'tc-add-rule' });
    rule.closest = sel => (sel === 'details' ? drawer : null);
    rule.checkVisibility = () => { checkVisibilityCalls += 1; return false; };

    const density = makeFakeElement('input', { id: 'tc-dense', checked: false });
    const title = makeFakeElement('div', { className: 'tc-title' });
    const root = makeFakeElement('section', { id: 'tc-analysis' });
    root.querySelector = sel => (sel === '.tc-title' ? title : null);
    title.querySelector = () => null;

    const one = (sel, scope) => {
        if (scope === root && sel === '.tc-title') return title;
        if (scope === title) return null;
        if (sel === '#tc-analysis, #tc-explorer, #tc-exchange') return root;
        if (sel === '#tc-add-rule') return rule;
        if (sel === '#tc-dense') return density;
        return null;
    };

    await withGlobals({
        location: new URL('https://ultros.invalid/flip-finder/Gilgamesh'),
        document: new EventTarget(),
        CSS: { supports: () => true },
        matchMedia: () => ({ matches: true }),
    }, () => {
        const controller = new AbortController();
        setupTables({
            one,
            all: () => [],
            el: (t, text, cls) => makeFakeElement(t, { textContent: text, className: cls }),
            link: () => makeFakeElement('a'),
            revision: '?v=test',
            read: () => true,
            storageSet: () => {},
            state: async () => ({}),
            dialogControl: async () => ({}),
            signal: controller.signal,
        });
        assert.equal(checkVisibilityCalls, 0, 'setupTables must not call rule.checkVisibility()');
        assert.equal(density.checked, true);
        assert.equal(drawer.listenerCount('toggle'), 1, 'closed #tc-column-filters should defer filter loading until toggle');
        controller.abort();
    });

    // Closed #tc-research on desktop (>= 881px with ::details-content) enhances immediately without checkVisibility.
    const researchDrawer = makeFakeElement('details', { id: 'tc-research', open: false });
    const researchRule = makeFakeElement('form', { id: 'tc-add-rule' });
    researchRule.closest = sel => (sel === 'details' ? researchDrawer : null);
    researchRule.checkVisibility = () => { checkVisibilityCalls += 1; return true; };
    let stateCalls = 0;

    await withGlobals({
        location: new URL('https://ultros.invalid/items'),
        document: new EventTarget(),
        CSS: { supports: () => true },
        matchMedia: () => ({ matches: true }),
    }, () => {
        const controller = new AbortController();
        setupTables({
            one: sel => (sel === '#tc-add-rule' ? researchRule : null),
            all: () => [],
            el: (t, text, cls) => makeFakeElement(t, { textContent: text, className: cls }),
            link: () => makeFakeElement('a'),
            revision: '?v=test',
            read: () => false,
            storageSet: () => {},
            state: async () => { stateCalls += 1; return {}; },
            dialogControl: async () => ({}),
            signal: controller.signal,
        });
        assert.equal(checkVisibilityCalls, 0, 'closed #tc-research must not call rule.checkVisibility()');
        assert.equal(researchDrawer.listenerCount('toggle'), 0, 'desktop #tc-research should enhance eagerly without waiting for toggle');
        assert.equal(stateCalls, 1, 'desktop #tc-research mounts filter panel immediately');
        controller.abort();
    });
});

test('workspace-resize avoids getBoundingClientRect after style writes on drag/keyboard preview', async () => {
    const { resize } = await import(asDataUrl(readStatic('workspace-resize.js'), 'workspace-resize-test'));

    let styleWriteCount = 0;
    let rectReadsAfterWrite = 0;
    let wroteSinceLastRead = false;

    const field = makeFakeElement('input', { id: 'tc-size-item', value: '320' });
    const header = makeFakeElement('th', { dataset: { widthKey: 'item', rankLabel: 'Item' } });
    header._onStyleWrite = () => { styleWriteCount += 1; wroteSinceLastRead = true; };
    header.getBoundingClientRect = () => {
        if (wroteSinceLastRead) rectReadsAfterWrite += 1;
        return { width: 320 };
    };

    const form = makeFakeElement('form', { id: 'tc-columns' });
    form.hidePopover = () => {};
    form.requestSubmit = () => {};
    const wrap = makeFakeElement('div', { id: 'tc-table-page' });
    wrap._onStyleWrite = () => { styleWriteCount += 1; wroteSinceLastRead = true; };
    const density = makeFakeElement('input', { id: 'tc-dense', checked: true });
    const page = makeFakeElement('div', { id: 'tc-page' });
    const docTarget = makeFakeElement('document');
    docTarget.documentElement = makeFakeElement('html');
    const windowTarget = makeFakeElement('window');

    const rafQueue = [];

    await withGlobals({
        window: windowTarget,
        document: docTarget,
        innerWidth: 320,
        innerHeight: 844,
        matchMedia: () => ({ matches: false, addEventListener: () => {} }),
        getComputedStyle: () => ({ position: 'sticky', fontSize: '16px' }),
        MutationObserver: class { observe() {} disconnect() {} },
        requestAnimationFrame: fn => { rafQueue.push(fn); return rafQueue.length; },
        cancelAnimationFrame: () => {},
        Event: class { constructor(type) { this.type = type; } },
    }, () => {
        resize(form, wrap, {
            one: sel => (sel === '#tc-dense' ? density : sel === '#tc-page' ? page : null),
            all: (sel, scope) => {
                if (scope === form && sel === '.tc-size-field') return [field];
                if (scope === wrap && sel === 'thead th[data-width-key]') return [header];
                return [];
            },
            el: (t, text, cls) => makeFakeElement(t, { textContent: text, className: cls }),
        });

        const grip = header.children.find(c => c.className.includes('tc-size-grip'));
        assert.ok(grip);
        assert.equal(rectReadsAfterWrite, 0, 'initial setup must not read getBoundingClientRect after style writes');

        // Keyboard End on pinned item column at 320px viewport (cap = max(160, 137.6) = 160px).
        grip.onkeydown({ key: 'End', shiftKey: false, preventDefault() {} });
        assert.equal(header.style.minWidth, '800px');
        assert.equal(rectReadsAfterWrite, 0, 'keyboard preview must not force sync reflow');
        assert.equal(grip.getAttribute('aria-valuetext'), '800 pixels · 160 pixels here');

        // Pointer drag rAF frames must not call getBoundingClientRect after style writes.
        grip.setPointerCapture = () => {};
        grip.hasPointerCapture = () => false;
        wroteSinceLastRead = false;
        grip.onpointerdown({ button: 0, isPrimary: true, pointerId: 1, clientX: 100, preventDefault() {} });
        grip.onpointermove({ type: 'pointermove', pointerId: 1, clientX: 140 });
        const dragRaf = rafQueue.pop();
        dragRaf();
        assert.equal(rectReadsAfterWrite, 0, 'drag rAF preview must not read getBoundingClientRect after style writes');
        assert.ok(styleWriteCount > 0);
    });
});

test('sparkline hover follows real observations without reading layout on each move', async () => {
    const { enableTooltips } = await import(asDataUrl(readStatic('workspace-tooltip.js'), 'sparkline-test'));
    const root = makeFakeElement('main');
    const doc = makeFakeElement('document');
    const shell = makeFakeElement('div');
    doc.getElementById = () => null;
    doc.querySelector = () => shell;
    doc.createElement = tag => makeFakeElement(tag);
    const svg = makeFakeElement('svg', { dataset: { spark: '0,1250,0,800,0', daily: 'true' } });
    const link = makeFakeElement('a');
    link.querySelector = () => svg;
    const points = [{ x: 0, y: 2 }, { x: 120, y: 26 }];
    svg.querySelector = () => ({ points });
    let reads = 0;
    svg.getScreenCTM = () => {
        reads++;
        return { a: .5, d: .5, e: 100, f: 80 };
    };
    svg.getBoundingClientRect = () => ({ top: 78, bottom: 95 });
    const window = makeFakeElement('window');
    await withGlobals({ window, document: doc, innerHeight: 600, getComputedStyle: () => ({ color: 'green' }) }, () => {
        const controller = new AbortController();
        enableTooltips(root, controller.signal, link, 101);
        const [card, dot] = shell.children;
        assert.ok(card.hidden);
        assert.equal(dot.children[0].textContent, '1,250 gil · 3d ago');
        assert.equal(dot.style.getPropertyValue('--spark-x'), '100px');
        assert.equal(dot.style.top, '81px');
        root.dispatchEvent({ type: 'pointermove', pointerType: 'mouse', clientX: 134 });
        assert.equal(dot.children[0].textContent, '800 gil · 1d ago');
        assert.equal(dot.style.getPropertyValue('--spark-x'), '160px');
        assert.equal(dot.style.top, '93px');
        assert.equal(reads, 1);
        window.dispatchEvent({ type: 'scroll' });
        assert.ok(dot._removed);

        // A newly rendered Trends row has a segmented path, including an isolated point.
        svg.dataset = { spark: '50,100,0,0,75' };
        svg.querySelector = sel => sel === 'path' ? { getAttribute: () => 'M2 22h0L6 2M18 12h0' } : null;
        svg.closest = () => svg;
        root.dispatchEvent({ type: 'pointerover', pointerType: 'mouse', target: svg, clientX: 104 });
        const hourly = shell.children.at(-1);
        assert.equal(hourly.children[0].textContent, '100 gil · 3h ago');
        root.dispatchEvent({ type: 'pointermove', pointerType: 'mouse', clientX: 109 });
        assert.equal(hourly.children[0].textContent, '75 gil · now');
        controller.abort();
        assert.ok(hourly._removed);
    });
});

test('workspace-tooltip reads anchor.getBoundingClientRect before mutating card DOM', async () => {
    const { enableTooltips } = await import(asDataUrl(readStatic('workspace-tooltip.js'), 'workspace-tooltip-test'));
    const events = [];

    const card = makeFakeElement('div', { id: 'tc-item-tooltip', hidden: true });
    let hiddenVal = true;
    Object.defineProperty(card, 'hidden', {
        get() { return hiddenVal; },
        set(v) { hiddenVal = Boolean(v); if (!hiddenVal) events.push('card.show'); },
    });
    card._onDomWrite = op => { if (op === 'replaceChildren') events.push('card.render'); };
    Object.defineProperty(card, 'offsetWidth', { get() { events.push('card.offsetWidth'); return 280; } });
    Object.defineProperty(card, 'offsetHeight', { get() { events.push('card.offsetHeight'); return 140; } });

    const anchor = makeFakeElement('a');
    anchor.href = 'https://ultros.invalid/item/Gilgamesh/5057';
    anchor.getBoundingClientRect = () => {
        events.push('anchor.getBoundingClientRect');
        return { left: 40, top: 80, bottom: 100, right: 160 };
    };

    const root = makeFakeElement('div', { id: 'tc-page' });
    const docTarget = makeFakeElement('document');
    docTarget.getElementById = id => (id === 'tc-item-tooltip' ? card : null);
    docTarget.querySelector = () => null;
    docTarget.createElement = tag => makeFakeElement(tag);
    const windowTarget = makeFakeElement('window');
    const rafQueue = [];

    await withGlobals({
        window: windowTarget,
        document: docTarget,
        location: new URL('https://ultros.invalid/items'),
        innerWidth: 1280,
        innerHeight: 800,
        fetch: async () => ({
            ok: true,
            json: async () => ({
                id: 5057, name: 'Iron Ingot', category: 'Metal', ilvl: 16,
                equip_level: 1, craftable: true, can_be_hq: true,
                nq: { price: 500, world: 'Gilgamesh' }, hq: { price: 800, world: 'Gilgamesh' },
            }),
        }),
        setTimeout: fn => { queueMicrotask(fn); return 1; },
        clearTimeout: () => {},
        requestAnimationFrame: fn => { rafQueue.push(fn); return 1; },
        cancelAnimationFrame: () => {},
    }, async () => {
        const controller = new AbortController();
        enableTooltips(root, controller.signal, anchor);
        await new Promise(r => setImmediate(r));
        await new Promise(r => setImmediate(r));

        assert.deepEqual(
            events,
            ['anchor.getBoundingClientRect', 'card.render', 'card.show'],
            'must read anchor geometry before renderCard/card.hidden=false and defer card.offsetWidth/Height to rAF'
        );
        assert.equal(card.style.left, '40px');
        assert.equal(card.style.top, '108px');
        assert.equal(rafQueue.length, 1);

        // Next animation frame refines dimensions after browser layout has already run.
        rafQueue.shift()();
        assert.ok(events.includes('card.offsetWidth') && events.includes('card.offsetHeight'));
        controller.abort();
    });
});
