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
};
