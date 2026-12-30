'use strict';
const assert = require('node:assert/strict');

module.exports = async function search(tab,visit,world) {
    await visit('/item/' + world + '/5057');
    const find = '#tc-find', list = '#tc-suggestions';
    await tab.waitForSelector('#tc-runtime');

    // No search script or index should download on initial page load.
    const resources = pattern => tab.evaluate(source => {
        const re = new RegExp(source);
        return performance.getEntriesByType('resource')
            .filter(r => re.test(r.name))
            .map(r => new URL(r.name).pathname).sort();
    }, pattern.source);
    assert.deepEqual(await resources(/\/workspace-search\.js/), [], 'Search module must stay lazy before focus');
    assert.deepEqual(await resources(/\/static\/search-index\//), [], 'Search index must stay lazy before focus');

    const input = (text,isComposing=false) => tab.$eval(find,(el,text,isComposing)=>{
        el.value=text;
        el.dispatchEvent(new InputEvent('input',{isComposing}));
    },text,isComposing);

    // Focusing warms the immutable client search index, while 1 char or active IME stays closed.
    const [indexRes] = await Promise.all([
        tab.waitForResponse(r => /\/static\/search-index\/[^/]+\/en\.json$/.test(new URL(r.url()).pathname)),
        tab.focus(find),
    ]);
    assert.equal(indexRes.status(), 200);
    assert.match(indexRes.headers()['cache-control'], /immutable/);
    // The index and module now start together. Receiving index headers
    // no longer implies that the module has installed the combobox.
    await Promise.all([tab.waitForSelector(list + ' .tc-local-hits'), indexRes.buffer()]);
    assert.equal((await resources(/\/workspace-search\.js/)).length, 1);
    assert.equal((await resources(/\/static\/search-index\//)).length, 1);

    await input('i');
    await input('iron', true);
    assert.equal(await tab.$eval(find, el => el.getAttribute('aria-expanded')), 'false');
    assert.ok(await tab.$eval(list, box => box.hidden), 'One letter or ongoing composition should not open suggestions');

    await tab.$eval(find, el => {
        el.dispatchEvent(new CompositionEvent('compositionend'));
        el.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape' }));
    });
    assert.ok(await tab.$eval(list, box => box.hidden), 'Escape closes suggestions');

    // Track any server suggestion fallback calls during local searches.
    await tab.evaluate(() => {
        const send = window.fetch;
        window.queries = new Map();
        window.fetch = (url, options) => {
            if (url !== '/market-beta/suggestions') return send(url, options);
            const [term] = JSON.parse(options.body).args;
            if (!term) return send(url, options);
            // Hold real Topcoat snapshots, ignoring abort so late responses can still arrive.
            const response = send(url, { ...options, signal: undefined });
            return new Promise(resolve => queries.set(term, {
                signal: options.signal, reply: () => resolve(response),
            }));
        };
    });

    // Local index handles 3-letter prefix and multi-step typing with zero server calls and node reuse.
    await input('iro');
    await tab.waitForSelector(list + ' a[href^="/item/"]', { visible: true });
    // Shorter names outrank Iron Ingot until the second word begins.
    await input('iron i');
    await tab.waitForSelector(list + ' a[href="/item/5057"]', { visible: true });
    await tab.evaluate(() => {
        window.__ironAnchor = document.querySelector('#tc-suggestions a[href="/item/5057"]');
    });
    await input('iron in');
    assert.equal(await tab.$eval(list, box => box.hidden), false, 'Dropdown must stay visible while refining');
    assert.equal(
        await tab.evaluate(() => document.querySelector('#tc-suggestions a[href="/item/5057"]') === window.__ironAnchor),
        true,
        'Matching result DOM node should be reused without flicker',
    );
    assert.equal(await tab.evaluate(() => window.queries.size), 0, 'Local hits should not POST /market-beta/suggestions');

    // Exercise the shipped index, including identically named guides and
    // tools. All Classic page titles must lead before any matching items.
    const pages = {
        'Flip Finder': '/flip-finder', 'Recipe Analyzer': '/recipe-analyzer', 'Leve Analyzer': '/leve-analyzer',
        'Currency Exchange': '/currency-exchange', 'Venture Analyzer': '/venture-analyzer',
        'Scrip Sources': '/scrip-sources', 'Vendor Resale': '/vendor-resale', 'Vendor Sell': '/vendor-sell',
        'FC Crafting Analyzer': '/fc-crafting-analyzer', 'Market Trends': '/trends', 'My Lists': '/list',
        Retainers: '/retainers', Settings: '/settings', Help: '/help', History: '/history', Alerts: '/alerts',
        'Flip Finder Help': '/help/flip-finder', 'Recipe Analyzer Help': '/help/recipe-analyzer',
        'Venture Analyzer Help': '/help/venture-analyzer',
        Recipes: '/recipe-analyzer', Leves: '/leve-analyzer', Ventures: '/venture-analyzer', Lists: '/list',
    };
    for (const [term, expected] of Object.entries(pages)) {
        await input(term);
        assert.equal(await tab.$eval(list + ' .tc-local-hits a', a => a.pathname), expected, term);
    }
    assert.equal(await tab.evaluate(() => window.queries.size), 0);

    await input('steel');
    await tab.waitForSelector(list + ' a', { visible: true });
    const hits = () => tab.$$eval(list + ' a', links => links.map(a => [a.id, a.pathname, a.textContent, a.dataset.query, a.origin === location.origin]));
    const shown = await hits();
    assert.ok(shown.length > 1 && shown.length <= 8);
    assert.ok(shown.every(([id,, text, query, local]) => id && text && query === 'steel' && local));

    for (const [key, id] of [['ArrowUp', shown[shown.length - 1][0]], ['ArrowDown', shown[0][0]]]) {
        await tab.keyboard.press(key);
        assert.equal(await tab.$eval(find, el => el.getAttribute('aria-activedescendant')), id);
        assert.deepEqual(await tab.$$eval(list + ' [aria-selected=true]', nodes => nodes.map(n => n.id)), [id]);
    }

    // Server fuzzy fallback: typo with 0 local hits clears stale selection and falls back to /market-beta/suggestions.
    const wait = q => tab.waitForFunction(q => queries.has(q), {}, q);
    await input('stelx');
    assert.equal(await tab.$eval(find, el => el.hasAttribute('aria-activedescendant')), false, 'Stale selection clears synchronously');
    await wait('stelx');
    const [fuzzyRes] = await Promise.all([
        tab.waitForResponse(r => new URL(r.url()).pathname === '/market-beta/suggestions' && JSON.parse(r.request().postData()).args[0] === 'irno'),
        input('irno'),
    ]);
    assert.equal(fuzzyRes.status(), 200);
    assert.match(fuzzyRes.headers()['cache-control'], /no-store/);
    await wait('irno');
    assert.ok(await tab.evaluate(() => queries.get('stelx').signal.aborted));
    await tab.evaluate(() => queries.get('irno').reply());
    await tab.waitForFunction(() => document.querySelector('#tc-suggestions .tc-remote-hits:not([hidden]) [data-query="irno"]'));

    // Late response for superseded typo must not replace current results.
    const fuzzyShown = await tab.$$eval('#tc-suggestions .tc-remote-hits a', ls => ls.map(a => a.pathname));
    await tab.evaluate(async () => {
        queries.get('stelx').reply();
        await new Promise(requestAnimationFrame);
    });
    assert.deepEqual(await tab.$$eval('#tc-suggestions .tc-remote-hits a', ls => ls.map(a => a.pathname)), fuzzyShown);

    // Clicking outside dismisses and aborts an in-flight fallback query.
    await input('pltesz');
    await wait('pltesz');
    await tab.evaluate(() => document.body.dispatchEvent(new PointerEvent('pointerdown', { bubbles: true })));
    await tab.evaluate(async () => {
        queries.get('pltesz').reply();
        await new Promise(requestAnimationFrame);
    });
    assert.deepEqual(await tab.$eval(find, el => [el.getAttribute('aria-expanded'), el.hasAttribute('aria-activedescendant')]), ['false', false]);
    assert.ok(await tab.$eval(list, box => box.hidden));
    assert.ok(await tab.evaluate(() => queries.get('pltesz').signal.aborted));

    // Full results pin an explicit market only on item links. A recipe can
    // share the item's name and icon, but has its own destination.
    await visit('/items?search=Iron+Ingot&world=' + encodeURIComponent(world.toLowerCase()));
    const links = await tab.$$eval('#tc-search-results li a', rows => rows.map(a => a.getAttribute('href')));
    assert.ok(links.includes('/item/' + world + '/5057'), 'Item links keep the canonical selected market');
    assert.ok(links.some(href => /^\/recipe\/\d+$/.test(href)), 'Recipe links stay unscoped');
    const scoped = '.tc-search input[type=hidden][name=world]';
    assert.equal(await tab.$eval(scoped, el => el.value), world);
    await tab.focus(find);
    await input('Iron Ingo');
    await tab.waitForSelector(list + ' a[href="/item/' + world + '/5057"][data-query="Iron Ingo"]', { visible: true });
    await tab.keyboard.press('Enter');
    await tab.waitForFunction(() => document.querySelector('#tc-search-results h1')?.textContent === 'Iron Ingo');
    assert.equal(new URL(tab.url()).searchParams.get('world'), world);
    assert.equal(await tab.$eval(scoped, el => el.value), world);

    // A new default price zone must not override a pinned search, nor
    // become a hidden field itself. Repeat through the browser's native GET.
    const zone = { name: 'PRICE_ZONE', url: new URL('/', tab.url()).href };
    const previousZone = (await tab.cookies()).find(c => c.name === zone.name);
    try {
        await tab.setCookie({ ...zone, value: world === 'Aether' ? 'Gilgamesh' : 'Aether' });
        await tab.setJavaScriptEnabled(false);
        await visit('/items?search=Iron+Ore&world=' + encodeURIComponent(world.toLowerCase()) + '&lang=en');
        assert.equal(await tab.$eval(scoped, el => el.value), world);
        await tab.$eval(find, el => { el.value = 'Iron Ingot'; el.focus(); });
        await Promise.all([tab.waitForNavigation({ waitUntil: 'domcontentloaded' }), tab.keyboard.press('Enter')]);
        assert.deepEqual(Object.fromEntries(new URL(tab.url()).searchParams), { lang: 'en', search: 'Iron Ingot', world });
        assert.ok(await tab.$('#tc-search-results a[href="/item/' + world + '/5057?lang=en"]'));
        for (const suffix of ['', '&world=unknown-market']) {
            await visit('/items?search=Iron+Ingot' + suffix);
            assert.equal(await tab.$(scoped), null);
            assert.ok(await tab.$('#tc-search-results a[href="/item/5057"]'));
        }
    } finally {
        await tab.setJavaScriptEnabled(true);
        if (previousZone) await tab.setCookie({ ...zone, value: previousZone.value });
        else await tab.deleteCookie(zone);
    }

    await visit('/help?lang=de');
    await tab.focus(find);
    await input('Hilfe');
    await tab.waitForSelector(list + ' .tc-remote-hits a:first-of-type[href="/help?lang=de"]', { visible: true });

    // Warm the English index before testing translated titles. The English
    // prefix alone would find other vendors and hide the requested tool.
    await visit('/help?lang=ja');
    await tab.focus(find);
    await tab.waitForFunction(() => document.querySelector('.tc-local-hits') &&
        performance.getEntriesByType('resource').some(r => r.name.includes('/static/search-index/')));
    await input('My Lists');
    await tab.waitForSelector(list + ' .tc-local-hits a[href="/list?lang=ja"]', { visible: true });
    await input('NPC転売');
    await tab.waitForSelector(list + ' .tc-remote-hits a[href="/vendor-resale?lang=ja"][data-query="NPC転売"]', { visible: true });
    await input('設定');
    await tab.waitForSelector(list + ' a[href="/settings?lang=ja"][data-query="設定"]', { visible: true });
    await tab.keyboard.press('Enter');
    await tab.waitForFunction(() => location.pathname === '/settings' &&
        new URL(location.href).searchParams.get('lang') === 'ja' && document.documentElement.lang === 'ja');

    const viewport = tab.viewport();
    try {
        await tab.setViewport({ width: 480, height: 844 });
        const shortcut = '.mobile-bar .mobile-bar-slot:nth-child(2)';
        await tab.waitForSelector('#tc-appearance:not([hidden])');
        await tab.click(shortcut);
        await tab.waitForSelector('#tc-find[role=combobox]:focus');
        await input('iron');
        await tab.keyboard.press('Tab');
        assert.ok(await tab.$('.tc-search-cancel:focus'));
        await tab.keyboard.press('Enter');
        assert.ok(await tab.$(shortcut + ':focus'));
        assert.equal(await tab.$('.tc-search:focus-within'), null);
        assert.equal(await tab.$eval(find, el => el.value), '');
    } finally {
        await tab.setViewport(viewport);
    }
};
