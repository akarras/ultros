'use strict';

const { test } = require('node:test');
const assert = require('node:assert/strict');
const { readFileSync } = require('node:fs');
const { resolve } = require('node:path');

const moduleUrl = source => 'data:text/javascript;base64,' + Buffer.from(source).toString('base64');
const source = name => readFileSync(resolve(__dirname, '../ultros/static', name), 'utf8');

test('locale survives dynamic navigation, prefetch and alert edits without forwarding private state', async t => {
    const listeners = new Map();
    globalThis.location = new URL('https://ultros.invalid/alerts?lang=ja&secret=draft');
    globalThis.document = {
        readyState: 'loading',
        addEventListener(type, listener, {signal, capture} = {}) {
            if (!signal) return;
            assert.equal(capture, true);
            listeners.set(type, listener);
            signal.addEventListener('abort', () => listeners.delete(type));
        },
    };
    globalThis.window = {addEventListener() {}};
    t.after(() => { delete globalThis.document; delete globalThis.location; delete globalThis.window; });
    const runtime = moduleUrl('export const visit = href => href;');
    const { navHref, languageLinks, visit, classicLinks } = await import(moduleUrl(source('workspace.js')
        .replace("'./workspace-runtime.js' + revision", JSON.stringify(runtime)) +
        '\nexport { navHref, languageLinks, visit, classicLinks };'));
    const controller = new AbortController();
    languageLinks(controller.signal, undefined);
    assert.equal(listeners.size, 0);
    assert.equal(navHref('/items'), '/items');
    for (const lang of ['en', 'de', 'fr', 'ja', 'cn', 'tc', 'ko']) {
        assert.equal(navHref('?tab=new#form', lang), '?tab=new&lang=' + lang + '#form');
    }
    assert.equal(navHref('/items', 'ja&next=login'), '/items');
    languageLinks(controller.signal, 'ja');
    for (const href of [
        '#help', '/items?lang=en', '/items?%6cang=de', '/login?next=/profile', '/logout',
        '/api/v1/list', '/group/invite/key', '/list/invite/key', '/plugin/consent',
        '/market-beta/settings', 'https://other.invalid/target', '//other.invalid/', '/\\other.invalid/',
    ]) assert.equal(navHref(href), href);
    assert.equal(await visit('https://ultros.invalid/list/7#add'), 'https://ultros.invalid/list/7?lang=ja#add');
    assert.equal(await visit(undefined), undefined);
    const anchor = {
        href: '/items?q=iron%20ore&metrics=a&metrics=b#list',
        getAttribute() { return this.href; },
        setAttribute(key, value) { this[key] = value; },
    };
    for (const type of ['mouseover', 'focusin', 'touchstart', 'pointerdown', 'click', 'contextmenu']) {
        listeners.get(type)({target: {closest: () => anchor}});
        assert.equal(anchor.href, '/items?q=iron%20ore&metrics=a&metrics=b&lang=ja#list');
    }
    const { itemDraft } = await import(moduleUrl(source('workspace-inbox.js') + '\nexport {itemDraft};'));
    const item = {};
    const form = {
        elements: {market: {value: 'Gilgamesh'}, namedItem: () => ({value: '42'}), hq: {checked: true}},
        addEventListener() {},
    };
    itemDraft({
        one: selector => selector === '#tc-alert-item' ? item : selector.startsWith('#tc-new-rule') ? form : null,
        all: () => [], signal: controller.signal, navHref,
    });
    assert.equal(item.href, '/item/Gilgamesh/42?quality=hq&lang=ja');
    controller.abort();
    assert.equal(listeners.size, 0);
    languageLinks(controller.signal, undefined);
    assert.equal(await visit('/items'), '/items');

    // The Classic toolbar outlives in-place updates from the language picker.
    let click;
    document.querySelector = () => null;
    document.addEventListener = (type, listener) => { if (type === 'click') click = listener; };
    classicLinks();
    const external = new Set();
    const next = {...anchor, pathname: '/items', origin: location.origin, hasAttribute: () => false, relList: external};
    for (const lang of ['en', 'fr']) {
        location.search = '?lang=' + lang + '&secret=draft';
        next.href = '/items';
        click({target: {closest: () => next}});
        assert.equal(next.href, '/items?lang=' + lang);
        assert.ok(external.has('external'));
    }
});
