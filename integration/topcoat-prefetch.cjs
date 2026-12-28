'use strict';
const assert = require('node:assert/strict');

// Test the actual runtime cache, including a click before the first byte.
// Gate reads in the page so this works with a fast local server too.
module.exports = async function prefetch(tab, visit, world) {
    await tab.bringToFront();
    await tab.mouse.move(0, 0);
    const results = '/items/category/48?world=' + encodeURIComponent(world) + '&q=Iron+Ingot';
    // Explorer can sort Eikon Iron Ingot ahead of the exact name.
    const exact = '#tc-explorer tbody th[scope=row] a[data-topcoat-link=intent][href$="/5057"]';
    const documentHtml = async path => {
        const [response] = await Promise.all([
            tab.waitForResponse(r => r.request().isNavigationRequest() && r.frame() === tab.mainFrame() && r.status() === 200),
            visit(path)
        ]);
        return response.text();
    };
    const {identifier} = await tab.evaluateOnNewDocument(() => {
        const send = window.fetch;
        window.reads = [];
        window.fetch = async (input, options) => {
            if (new Headers(options?.headers).get('X-Topcoat-Runtime') === 'true') {
                const url = new URL(input, location.href);
                window.reads.push({href:url.href});
                if (window.holdRead) {
                    window.holdRead = false;
                    await new Promise(resolve => { window.releaseRead = resolve; });
                }
            }
            return send(input, options);
        };
    });
    const idle = () => tab.evaluate(async () => {
        if (document.readyState !== 'complete') await new Promise(done => addEventListener('load', done, {once:true}));
        await new Promise(requestIdleCallback);
        return window.reads.length;
    });
    let enabled;
    try {
        // The parent suite starts with Data Saver on.
        await visit(results);
        await tab.waitForSelector(exact);
        await tab.waitForSelector('#tc-appearance:not([hidden])');
        assert.equal(await idle(), 0, 'Data Saver must suppress idle reads');
        enabled = await tab.evaluateOnNewDocument(() => {
            delete navigator.connection;
            window.holdRead = true;
        });

        await tab.deleteCookie({name:'TC_CSS',url:tab.url()});
        const cold = await documentHtml(results);
        assert.ok(cold.includes('<style id="tc-initial-css"'), 'A cold document should include its styles');
        const source = tab.url();
        const target = await tab.$eval(exact, a => a.href);
        await tab.waitForFunction(() => !!window.releaseRead);
        await tab.waitForFunction(() => document.cookie.includes('TC_CSS='));
        assert.ok(await tab.evaluate(() => !document.querySelector('#tc-initial-css') &&
            document.getElementById('tc-css-explorer')?.sheet != null),
            'Enable the cached styles before removing inline CSS');
        assert.deepEqual(await tab.evaluate(() => reads.map(r => r.href)), [target],
            'Prepare the exact item before partial name matches');
        await tab.$eval(exact, a => a.click());
        assert.equal(await tab.evaluate(() => reads.length), 1, 'Click must join the in-flight read');
        await tab.evaluate(() => releaseRead());
        await tab.waitForFunction(href => location.href === href && document.querySelector('#overview'), {}, target);
        assert.ok(await tab.evaluate(() => !document.querySelector('#tc-initial-css') &&
            !!document.getElementById('tc-css-item')?.sheet &&
            [...document.querySelectorAll('head > link[rel=stylesheet]:not([id])')].every(node =>
                node.sheet && !node.disabled && !node.media)),
            'The new page should use its own styles and activate the cached common styles');
        await tab.waitForFunction(href => reads.some(r => r.href === href), {}, source);
        await tab.goBack();
        await tab.waitForSelector(exact);
        assert.equal(tab.url(), source);
        assert.equal(await tab.evaluate(href => reads.filter(r => r.href === href).length, source), 1,
            'Back should reuse the results, including the original world and filter');

        // A save must make even a finished preload unusable.
        await tab.waitForFunction(href => performance.getEntriesByName(href).length === 2 &&
            document.getElementById('tc-css-item')?.sheet, {}, target);
        await tab.evaluate(selector => {
            dispatchEvent(new Event('topcoat:invalidate-prefetches'));
            document.querySelector(selector).click();
        }, exact);
        await tab.waitForSelector('#overview');
        assert.equal(await tab.evaluate(href => reads.filter(r => r.href === href).length, target), 3);

        // A keyboard selection never focuses its link. Prepare only the
        // chosen result, then reuse it when the player presses Enter.
        await visit('/about');
        await tab.waitForSelector('#tc-appearance:not([hidden])');
        await tab.focus('#tc-find');
        await tab.waitForFunction(() => performance.getEntriesByType('resource').some(r =>
            r.name.includes('/static/search-index/')) && document.querySelector('.tc-local-hits'));
        await tab.type('#tc-find', 'iron ingot');
        await tab.waitForSelector('#tc-suggestions a[href="/item/5057"]', {visible:true});
        assert.equal(await tab.evaluate(() => reads.length), 0);
        await tab.keyboard.press('ArrowDown');
        await tab.waitForFunction(() => !!window.releaseRead);
        const selected = await tab.$eval('#tc-suggestions a[aria-selected=true]', a => a.href);
        assert.deepEqual(await tab.evaluate(() => reads.map(r => r.href)), [selected]);
        await tab.evaluate(() => releaseRead());
        await tab.keyboard.press('Enter');
        await tab.waitForSelector('#overview');
        assert.equal(await tab.evaluate(href => reads.filter(r => r.href === href).length, selected), 1);

        await visit('/help');
        const guides = await tab.$$eval('.tc-guide-grid > a[data-topcoat-link=intent]', links => links.map(a => a.href));
        assert.ok(guides.length > 3, 'Use a grid with more guides than the idle limit');
        await tab.waitForFunction(() => !!window.releaseRead);
        await tab.evaluate(() => releaseRead());
        await tab.waitForFunction(href => performance.getEntriesByName(href).length, {}, guides[2]);
        await idle();
        assert.deepEqual(await tab.evaluate(() => reads.map(r => r.href)), guides.slice(0,3));

        const repeat = await documentHtml('/');
        const home = tab.url();
        assert.ok(!repeat.includes('<style id="tc-initial-css"'), 'Repeat visits should use cached stylesheets');
        const shortcuts = await tab.$$eval('.tc-shortcuts > a[data-topcoat-link=intent]', links => links.map(a => a.href));
        await tab.waitForFunction(() => !!window.releaseRead);
        assert.equal(await idle(), 1);
        await tab.evaluate(() => releaseRead());
        await tab.waitForFunction(n => reads.length >= n, {}, shortcuts.length);
        assert.deepEqual(await tab.evaluate(() => reads.map(r => r.href)), shortcuts,
            'Only public shortcuts can load ahead, never the private list');
        assert.ok(shortcuts.length > 0 && shortcuts.length <= 3);

        // A preference changed outside the current document invalidates
        // prepared pages, even without a local save event.
        const shortcut = shortcuts[0];
        await tab.waitForFunction(href => performance.getEntriesByName(href).length, {}, shortcut);
        await tab.setCookie({url:tab.url(),name:'theme_mode',value:'light'});
        await tab.$eval('.tc-shortcuts > a[data-topcoat-link=intent]', a => a.click());
        await tab.waitForFunction(href => reads.filter(r => r.href === href).length === 2, {}, shortcut);
        await tab.waitForFunction(() => document.documentElement.dataset.theme === 'light');
        await tab.waitForFunction(href => reads.some(r => r.href === href), {}, home);
        await tab.goBack();
        await tab.waitForSelector('.tc-shortcuts');
        assert.equal(await tab.evaluate(href => reads.filter(r => r.href === href).length, home), 1,
            'Back to Home should reuse the read with the new preference');
        assert.equal(await tab.evaluate(() => document.documentElement.dataset.theme), 'light');

        await stylesheetRecovery(tab, results, exact);
    } finally {
        await tab.setCookie({url:tab.url(),name:'theme_mode',value:'dark'});
        if (enabled) await tab.removeScriptToEvaluateOnNewDocument(enabled.identifier);
        await tab.removeScriptToEvaluateOnNewDocument(identifier);
    }
};

// Exercise the real stylesheet loader without the suite's Data Saver override.
async function stylesheetRecovery(tab, results, exact) {
    const page = await tab.browserContext().newPage();
    const help = new URL('/help', tab.url());
    let hold, release;
    try {
        await page.setViewport(tab.viewport());
        await page.setCacheEnabled(false);
        await page.deleteCookie({name:'TC_CSS', url:help.href});
        await page.setRequestInterception(true);
        let fail = true;
        page.on('request', async request => {
            const url = new URL(request.url());
            if (url.origin !== help.origin && !['data:', 'blob:'].includes(url.protocol)) {
                return request.respond({status:200, body:'', contentType:'application/javascript'});
            }
            if (url.pathname === '/static/workspace.css') {
                if (fail) return request.abort();
                await (hold ?? new Promise(resolve => setTimeout(resolve, 1300)));
            }
            return request.continue();
        });
        const styled = () => page.$eval('.tc-tools', tools => getComputedStyle(tools).display === 'flex');
        await page.goto(help.href);
        await page.waitForFunction(() => !document.querySelector('link[href^="/static/workspace.css"]'));
        assert.ok(await styled());
        assert.ok(await page.evaluate(() => document.querySelector('#tc-initial-css') && !document.cookie.includes('TC_CSS=')));
        fail = false;
        await page.reload();
        assert.ok(await styled());
        await page.waitForFunction(() => document.cookie.includes('TC_CSS=') && !document.querySelector('#tc-initial-css'));
        assert.ok(await styled());

        // A quick click can overtake the cache fill. Hold the shared CSS
        // until the new page is rendered and check both parts of its layout.
        await page.deleteCookie({name:'TC_CSS', url:help.href});
        hold = new Promise(resolve => { release = resolve; });
        await page.goto(new URL(results, help).href, {waitUntil:'domcontentloaded'});
        await page.waitForSelector('#tc-appearance:not([hidden])');
        const origin = await page.evaluate(() => performance.timeOrigin);
        await page.$eval(exact, a => a.click());
        await page.waitForSelector('#overview');
        assert.equal(await page.evaluate(() => performance.timeOrigin), origin);
        assert.ok(await styled(), 'Keep the shared rules until the linked sheets are ready');
        assert.deepEqual(await page.evaluate(() => ({
            common: !!document.querySelector('#tc-initial-css'),
            // Back can already be preparing the inactive Explorer sheet.
            explorer: !!document.querySelector('#tc-initial-page, #tc-css-explorer:not([media="not all"])'),
            item: !!document.getElementById('tc-css-item')?.sheet && !document.getElementById('tc-css-item').media,
        })), {common:true, explorer:false, item:true}, 'Replace the Explorer rules with the item rules');
        release();
        await page.waitForFunction(() => document.cookie.includes('TC_CSS=') && !document.querySelector('#tc-initial-css'));
        assert.ok(await styled());
    } finally {
        release?.();
        await page.close();
        await tab.bringToFront();
    }
}
