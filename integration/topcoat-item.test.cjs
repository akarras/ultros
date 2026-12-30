'use strict';
const {test} = require('node:test');
const assert = require('node:assert/strict');

test('stock pricing keeps all excluded worlds from checkbox submissions and pager links', async () => {
    const {basketPricingPath} = await import('../ultros/static/workspace-basket.js');
    const base = 'https://ultros.invalid/item/Aether/5057';
    for (const query of [
        'exclude-worlds=73&exclude-worlds=54&exclude-worlds=63',
        'exclude-worlds=73%2C54%2C63',
        'exclude-worlds=73,54&exclude-worlds=63',
    ]) {
        const href = base + '?' + query + '&quantity=35&quality=hq&quality=nq&page=2&pick=79&item=7&stock=5&zone=Test';
        const path = basketPricingPath(href, 'Aether', '5057', 35);
        const url = new URL(path, base);
        assert.equal(url.pathname, '/market-beta/inventory/basket');
        assert.deepEqual(url.searchParams.getAll('exclude-worlds'), ['73,54,63']);
        assert.deepEqual(Object.fromEntries(url.searchParams), {
            'exclude-worlds':'73,54,63', quality:'nq', page:'2', pick:'79',
            view:'basket', item:'5057', zone:'Aether', need:'35',
        });
    }
    assert.ok(!basketPricingPath(base, 'Aether', '5057', 35).includes('exclude-worlds'));
});

test('basket repricing forwards a validated language override without private fields', async () => {
    const {basketPricingPath} = await import('../ultros/static/workspace-basket.js');
    const base = 'https://ultros.invalid/item/Aether/5057';
    for (const [value, expected] of [['fr', 'fr'], ['ja&lang=en', 'en'], ['ja%26secret%3D1', null]]) {
        const path = basketPricingPath(base + '?draft=private&lang=' + value, 'Aether', '5057', 35);
        assert.equal(new URL(path, base).searchParams.get('lang'), expected);
        assert.doesNotMatch(path, /draft|private|secret/);
    }
});

test('Where to buy opens Jenova listings with independent book and chart qualities', async () => {
    const {worldHref} = await import('../ultros/static/workspace-compare.js');
    const page = new URL('https://ultros.invalid/item/Gilgamesh/5057?view=listings&quality=hq&hq=nq&period=7');
    const expected = '/item/Jenova/5057?view=listings&quality=hq&hq=nq&period=7#listings';
    assert.equal(worldHref(page.search, 'Jenova', 5057), expected);
    page.searchParams.set('view', 'worlds');
    const stale = '&market=North-America&world=Gilgamesh&page=2&against=1&worlds=63&compare-buy-from=Faerie';
    assert.equal(worldHref(page.search + stale, 'Jenova', 5057), expected);
});

test('changing chart days updates Compare worlds and other same-item destinations in place', async () => {
    const {chartLinkHref} = await import('../ultros/static/workspace-plot.js');
    const page = new URL('https://ultros.invalid/item/Gilgamesh/5057?view=listings&quality=hq&hq=nq&period=30');
    const change = href => chartLinkHref(href, page, 5057, '7', '30', 1_780_000_024);
    const compare = '/item/Gilgamesh/5057?view=worlds&market=North-America&quality=hq&hq=nq&period=7#listings';
    const world = '/item/Jenova/5057?view=listings&quality=hq&hq=nq&period=7#listings';
    const sales = '?view=sales&quality=hq&hq=nq&period=7#listings';
    for (const href of [compare, world, sales]) {
        assert.equal(change(href), href.replace('period=7', 'period=30'));
    }
    assert.equal(change(world.replace('5057', '5058')), undefined);
    assert.equal(change('https://elsewhere.invalid' + world), undefined);
    assert.equal(change(world.replace('period=7', 'period=90')), undefined);
    assert.equal(change(world.replace('view=listings', 'full=1')), undefined);
});

test('in-place chart periods replace stale windows on Classic, study and compact links', async () => {
    const {setChartWindow} = await import('../ultros/static/workspace-plot.js');
    const now = 1_780_000_024;
    for (const [quality, chart] of [['hq','true'], ['nq','nq']]) {
        const implicit = new URL('https://ultros.invalid/item/Aether/5057?full=1&quality=' + quality);
        setChartWindow(implicit, '30', now, null);
        assert.equal(implicit.searchParams.get('hq'), chart);
        setChartWindow(implicit, '', now, null);
        assert.equal(implicit.searchParams.has('hq'), false);
        assert.equal(implicit.searchParams.get('quality'), quality);
        const override = new URL('https://ultros.invalid/item/Aether/5057?full=1&quality=hq&hq=' + chart);
        for (const period of ['7', '90', '']) {
            setChartWindow(override, period, now);
            assert.equal(override.searchParams.get('hq'), chart);
        }
    }
    for (const kind of ['full=1&quantity=35', 'view=overlay&need=35', 'view=sales&need=35']) {
        const url = new URL('https://ultros.invalid/item/Aether/5057?' + kind
            + '&quality=hq&hq=false&exclude-worlds=73,54&period=30&range=1mo#market-history');
        const params = url.searchParams;
        const classic = params.has('full');
        const compact = params.get('view') === 'sales';
        for (const [period, range] of [['90',null], ['365','1y'], ['30','1mo'], ['7','7d'], ['',null]]) {
            setChartWindow(url, period, now);
            assert.equal(params.get('period'), classic || !period ? null : period);
            assert.equal(params.get('range'), compact ? null : range);
            const bounded = !compact && period === '90';
            assert.equal(params.get('from'), bounded ? String(now - 90 * 86400) : null);
            assert.equal(params.get('to'), bounded ? String(now) : null);
            assert.equal(params.get('quality'), 'hq');
            assert.equal(params.get('hq'), 'false');
            assert.equal(params.get(classic ? 'quantity' : 'need'), '35');
            assert.equal(params.get('exclude-worlds'), '73,54');
            assert.equal(url.hash, '#market-history');
        }
    }
});
