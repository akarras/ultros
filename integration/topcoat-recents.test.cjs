'use strict';
const {test, beforeEach} = require('node:test');
const assert = require('node:assert/strict');
const {readFileSync} = require('node:fs');
const {pathToFileURL} = require('node:url');
const {resolve} = require('node:path');

function node(tag) {
    return Object.assign(new EventTarget(), {
        tag, dataset:{}, children:[], textContent:'',
        append(...children) {
            for (const child of children) child.parent = this;
            this.children.push(...children);
        },
        after(child) { this.parent.append(child); },
        replaceChildren(...children) { this.children = []; this.append(...children); },
        setAttribute(key, value) { this[key] = value; },
    });
}

const response = data => ({ok:true, json: async () => data});
function series(id, first, last) {
    const points = Array(24).fill(0);
    points[1] = first;
    points[22] = last;
    return {item_id:id, hq:false, world_id:63, points, first_price:first, last_price:last};
}
const tick = () => new Promise(resolve => setImmediate(resolve));
let root, requests, recentPrices, controller;
beforeEach(async () => {
    root = node('section');
    root.dataset = {lang:'en', world:'Gilgamesh', saleLabel:'NQ Sale avg. · 24h Δ', block:'128', version:'test',
        heading:'Recently viewed', allHistory:'All history', itemLabel:'Item', clear:'Clear All', confirmClear:'Confirm Clear?'};
    globalThis.document = Object.assign(node('document'), {
        readyState:'loading', querySelector:() => root, createElement:node, createElementNS:(_,tag) => node(tag),
    });
    globalThis.window = new EventTarget();
    globalThis.location = new URL('https://ultros.invalid/');
    controller = new AbortController();
    requests = [];
    ({recentPrices} = await import('../ultros/static/workspace-recents.js'));
});

async function showHome() {
    const base = resolve(__dirname, '../ultros/static');
    const moduleURL = pathToFileURL(resolve(base, 'workspace-recents.js')).href;
    const source = readFileSync(resolve(base, 'workspace.js'), 'utf8')
        .replace("'./workspace-recents.js' + revision", JSON.stringify(moduleURL));
    const {renderRecents} = await import('data:text/javascript;base64,' +
        Buffer.from(source + '\nexport {renderRecents};').toString('base64'));
    renderRecents(controller.signal);
    await tick();
}

test('home keeps eight localized offers and batches only visible unique NQ IDs without viewing order', async () => {
    location.search = '?lang=de';
    Object.assign(root.dataset, {market:'Gilgamesh', lang:'de', saleLabel:'NQ Durchschnittlicher Verkaufspreis · 24h Δ'});
    globalThis.localStorage = {getItem:() => '[0,2147483648,8,2,2,3,4,5,6,7,9,10]'};
    globalThis.fetch = async (url, options) => {
        requests.push({url, options});
        if (url.includes('item-names')) return response({8:'Eisenbarren'});
        if (url.includes('item-card')) return response({nq:{price:1000}, hq:{price:1800}});
        return response({world_id:63, series:[
            series(2,0,0), series(8,1000,1200), {...series(8,1000,9000), hq:true},
        ]});
    };
    await showHome();
    const entries = root.children[1].children;
    assert.equal(entries.length, 8);
    assert.equal(requests.filter(r => r.url.endsWith('?lang=de')).length, 8);
    assert.ok(requests.some(r => r.url === '/static/item-names/test/de/0'));
    const posts = requests.filter(r => r.options.method === 'POST');
    assert.equal(posts.length, 1);
    assert.ok(requests.every(r => r.options.credentials === 'omit' && r.options.referrerPolicy === 'no-referrer'));
    const [{url, options}] = posts;
    assert.equal(url, '/api/v1/sparklines/Gilgamesh');
    assert.equal(options.credentials, 'omit');
    assert.equal(options.referrerPolicy, 'no-referrer');
    assert.equal(options.redirect, 'error');
    assert.deepEqual(JSON.parse(options.body), {hours:24, items:[2,3,4,5,6,7,8].map(id => [id,false])});
    const [item,sale] = entries[0].children;
    assert.deepEqual(item.children[1].children.map(el => el.textContent), ['Eisenbarren','1.000 · HQ 1.800']);
    assert.equal(root.children[0].children[1].href, '/history?lang=de');
    assert.equal(item.href, '/item/Gilgamesh/8?lang=de');
    assert.equal(sale.href, '/item/Gilgamesh/8?quality=nq&lang=de#market-history');
    const [title,price,delta,svg] = sale.children;
    assert.equal(title.textContent, root.dataset.saleLabel);
    assert.equal(price.textContent, '1.200');
    assert.match(delta.textContent, /^\+20,0\s*%$/);
    assert.equal(delta.className, 'tc-gain');
    assert.equal(svg.dataset.spark, series(8,1000,1200).points.join(','));
    assert.equal(svg.children[0].points, '3.5,22.0 76.5,2.0');
    assert.equal(svg.children[1].d, 'M3.5,22.0H0 M76.5,2.0H80');
    assert.ok(entries.slice(1).every(entry => entry.children.length === 1));
});

test('a wider market keeps its offers and identifies home-world sales, including on a localized return visit', async () => {
    globalThis.localStorage = {getItem:() => '[5057]'};
    document.querySelector = selector => selector === '.tc-world' ? {dataset:{home:'Faerie'}} : root;
    globalThis.fetch = async (url, options) => {
        requests.push(url);
        if (options.method === 'POST') return response({world_id:63, series:[series(5057,800,1200)]});
        if (url.includes('item-card')) return response({nq:null, hq:{price:500, world:'Cactuar'}});
        return response({});
    };
    for (const market of ['Aether','North-America']) {
        location.search = '?world=' + market + '&lang=ja';
        Object.assign(root.dataset, {world:'', market, lang:'ja', heading:'最近見たアイテム',
            allHistory:'すべての履歴', saleLabel:'NQ 平均販売価格 · 24h Δ'});
        await showHome();
        const [item, sale] = root.children[1].children[0].children;
        assert.equal(item.href, '/item/' + market + '/5057?lang=ja');
        assert.equal(item.children[1].children[1].textContent, 'HQ 500');
        assert.equal(sale?.href, '/item/Faerie/5057?quality=nq&lang=ja#market-history');
        assert.match(sale.children[0].textContent, /Faerie/);
        // A cold dictionary must not leave English headings on a Japanese page.
        assert.equal(root.children[0].children[0].textContent, '最近見たアイテム');
        assert.match(root.children[0].children[1].textContent, /すべての履歴/);
        controller.abort();
        controller = new AbortController();
    }
    assert.deepEqual(requests.filter(url => url.includes('sparklines')), Array(2).fill('/api/v1/sparklines/Faerie'));
});

test('empty home waits for the first item from another tab and hands off later updates once', async () => {
    let stored = '[]';
    globalThis.localStorage = {getItem:() => stored};
    root.dataset.market = 'Gilgamesh';
    globalThis.fetch = async url => { requests.push(url); return response({}); };
    const changed = (key = 'recently_viewed') => window.dispatchEvent(Object.assign(new Event('storage'), {key}));
    await showHome();
    changed();
    await tick();
    assert.deepEqual(requests, []);
    stored = '[5057]';
    changed('unrelated');
    await tick();
    assert.deepEqual(requests, []);
    changed();
    changed(); // A second notification arrives while the module is loading.
    await tick();
    assert.equal(root.children[1]?.children[0].children[0].href, '/item/Gilgamesh/5057');
    stored = '[]';
    changed();
    assert.equal(root.children.length, 0);
    stored = '[17]';
    changed();
    await tick();
    assert.equal(root.children[1].children[0].children[0].href, '/item/Gilgamesh/17');
    assert.deepEqual(requests.filter(url => url.includes('item-card')),
        ['/market-beta/item-card/Gilgamesh/5057','/market-beta/item-card/Gilgamesh/17']);
    controller.abort();
});

test('an initially empty home rechecks history on restore and stops listening on navigation', async () => {
    let stored = null;
    globalThis.localStorage = {getItem:() => stored};
    globalThis.fetch = async url => { requests.push(url); return response({}); };
    await showHome();
    controller.abort();
    stored = '[5057]';
    const restore = () => window.dispatchEvent(Object.assign(new Event('pageshow'), {persisted:true}));
    restore();
    await tick();
    assert.deepEqual(requests, []);
    controller = new AbortController();
    stored = null;
    await showHome();
    stored = '[5057]';
    restore();
    await tick();
    assert.equal(root.children[1]?.children[0].children[0].href, '/item/5057');
    assert.equal(requests.length, 1);
    controller.abort();
});

test('home confirms clearing all history, respects cross-tab updates and cancels pending reads', async () => {
    let stored = '[8,2,3,4,5,6,7,1,9]';
    globalThis.localStorage = {
        getItem:() => stored,
        setItem(key, value) { assert.equal(key, 'recently_viewed'); stored = value; },
    };
    Object.assign(root.dataset, {market:'Gilgamesh', clear:'Alle löschen', confirmClear:'Löschen bestätigen?'});
    globalThis.fetch = async (url, options) => {
        if (options.method === 'POST') requests.push(options.signal);
        return response({});
    };
    await showHome();
    const clear = () => root.children[0].children.find(child => child.tag === 'button');
    assert.equal(clear()?.textContent, 'Alle löschen');
    clear().dispatchEvent(new Event('click'));
    assert.equal(clear().textContent, 'Löschen bestätigen?');
    assert.equal(JSON.parse(stored).length, 9);
    stored = '[17]'; // A second tab has written before its storage event arrives.
    clear().dispatchEvent(new Event('click'));
    assert.equal(stored, '[17]');
    assert.equal(root.children[1].children.length, 1);
    assert.equal(requests[0].aborted, true);
    clear().dispatchEvent(new Event('click'));
    clear().dispatchEvent(new Event('click'));
    assert.equal(stored, '[]');
    assert.equal(root.children.length, 0);
    assert.equal(requests[1].aborted, true);
    controller.abort();
});

test('change follows Classic thresholds, signed rounding, missing baselines and flat trades', async () => {
    const cases = [
        [2000,2001,'+0.1%','tc-dim'], [2000,1999,'-0.1%','tc-dim'],
        [2500,2499,'—','tc-dim'], [80,81,'+1.2%','tc-gain'],
        [1000,800,'-20.0%','tc-loss'], [0,100,'—','tc-dim'], [100,100,'—','tc-dim'],
    ];
    const cards = cases.map((_,i) => ({id:i+1, row:node('li'), label:node('span')}));
    globalThis.fetch = async () => response({world_id:63, series:cases.map(([a,b],i) => series(i+1,a,b))});
    await recentPrices(root, cards, controller.signal);
    for (const [i,card] of cards.entries()) {
        const delta = card.row.children[0].children[2];
        assert.deepEqual([delta.textContent, delta.className], cases[i].slice(2));
    }
});

test('one traded hour retains its real age, while missing or malformed rows do not imply a sale', async () => {
    const cards = [1,2,3,4,5].map(id => ({id, row:node('li'), label:node('span')}));
    const one = series(1,250,250);
    one.points[22] = 0;
    const invalid = series(2,100,300);
    invalid.points[3] = null; // The endpoint sends unsigned integers and uses zero for gaps.
    globalThis.fetch = async () => response({world_id:63, series:[
        one, invalid, {...series(3,20,30), points:null}, {...series(4,20,30), world_id:12},
    ]});
    await recentPrices(root, cards, controller.signal);
    const [, price, delta, svg] = cards[0].row.children[0].children;
    assert.equal(price.textContent, '250');
    assert.equal(delta.textContent, '—');
    assert.equal(svg.dataset.spark.split(',').lastIndexOf('250'), 1);
    assert.equal(svg.children[0].points, '3.5,22.0');
    assert.ok(cards.slice(1).every(card => !card.row.children.length));
});

test('history requests only the current page and ignores late responses after storage changes', async () => {
    const list = node('ol');
    root.querySelector = key => key === 'ol' ? list : node(key);
    location.search = '?page=2';
    let stored = JSON.stringify(Array.from({length:50}, (_,i) => 50-i));
    globalThis.localStorage = {getItem:() => stored};
    let finish;
    globalThis.fetch = async (url, options) => {
        if (url.includes('item-names')) return response({});
        requests.push({url, options});
        return new Promise(resolve => { finish = resolve; });
    };
    const {enableHistory} = await import('../ultros/static/workspace-history.js');
    enableHistory(controller.signal);
    await tick();
    assert.equal(requests.length, 1);
    const [{url,options}] = requests;
    assert.equal(url, '/api/v1/sparklines/Gilgamesh');
    assert.deepEqual(JSON.parse(options.body).items, Array.from({length:24}, (_,i) => [i+3,false]));
    const old = list.children[0];
    assert.equal(old.children[0].href, '/item/Gilgamesh/26');
    stored = '[]';
    window.dispatchEvent(new Event('storage'));
    assert.equal(options.signal.aborted, true);
    finish(response({world_id:63, series:[series(26,20,30)]}));
    await tick();
    assert.equal(list.children.length, 0);
    assert.equal(old.children.length, 1);
    assert.equal(requests.length, 1);
});

test('history keeps localized names and paging with or without a saved home world', async () => {
    const {enableHistory} = await import('../ultros/static/workspace-history.js');
    location.search = '?lang=ja';
    globalThis.localStorage = {getItem:() => JSON.stringify(Array.from({length:25}, (_,i) => i+1))};
    globalThis.fetch = async (url, options) => {
        requests.push(url);
        if (options.method === 'POST') return response({world_id:63,series:[series(1,100,120)]});
        return response({1:'アイテム'});
    };
    for (const world of ['', 'Gilgamesh']) {
        const list = node('ol'), nav = node('nav');
        root.querySelector = key => ({ol:list, nav})[key] || node(key);
        Object.assign(root.dataset, {lang:'ja', world, older:'次のページを読み込む'});
        const visit = new AbortController();
        enableHistory(visit.signal);
        await tick();
        visit.abort();
        const [link,sale] = list.children[0].children;
        assert.equal(link.children[1].textContent, 'アイテム');
        assert.equal(nav.children[0].href, '?lang=ja&page=2');
        assert.equal(nav.children[0].textContent, '次のページを読み込む →');
        assert.equal(!!sale, !!world);
        if (sale) assert.equal(sale.children[1].textContent, '120');
    }
    assert.deepEqual(requests, ['/static/item-names/test/ja/0', '/static/item-names/test/ja/0',
        '/api/v1/sparklines/Gilgamesh']);
});

test('wide markets and analytics outages preserve the offer without fabricating a sale', async () => {
    globalThis.fetch = async url => {
        requests.push(url);
        if (url.includes('sparklines')) throw new Error('unavailable');
        return response({nq:{price:50}});
    };
    for (const market of ['Aether','Gilgamesh']) {
        Object.assign(root.dataset, {market, world:market === 'Aether' ? '' : market});
        const row = node('li'), label = node('span');
        row.append(label);
        await recentPrices(root, [{row,label,id:1}], controller.signal);
        await tick();
        assert.equal(row.children.length, 2);
        assert.equal(row.children[1].textContent, '50');
    }
    assert.deepEqual(requests.filter(url => url.includes('sparklines')), ['/api/v1/sparklines/Gilgamesh']);
});
