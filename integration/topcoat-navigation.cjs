'use strict';
const assert = require('node:assert/strict');

// A document load and a Topcoat render should produce the same page. Check
// the actual wire protocol as well as the rendered result and the URL.
module.exports = async function navigation(tab, visit, world) {
    const destination = '/help/flip-finder';
    const guide = '.tc-guide-grid a[href="'+destination+'"][data-topcoat-link=intent]';
    const runtime = request => request.headers()['x-topcoat-runtime'] === 'true';
    const requests = [];
    const record = request => { if (runtime(request)) requests.push(request); };
    tab.on('request',record);
    try {
        await visit('/help');
        await tab.waitForSelector('#tc-appearance:not([hidden])');
        const openDefaults = async () => {
            await tab.click('.tc-world');
            await tab.waitForSelector('#tc-worlds[open] #tc-world-form .tc-place',{visible:true,timeout:6000});
            await tab.keyboard.press('Escape');
            await tab.waitForSelector('#tc-worlds',{hidden:true});
        };
        await openDefaults();
        await tab.type('#tc-find','steel');
        await tab.waitForSelector('#tc-suggestions a',{visible:true});
        const initial = await tab.title();
        const shell = await tab.$('#ultros-workspace');
        const pending = tab.waitForResponse(r => runtime(r.request()) && new URL(r.url()).pathname === destination);
        await tab.focus(guide);
        const preload = await pending;
        assert.equal(preload.request().method(),'POST');
        assert.ok(!preload.request().postData().includes('steel'),'Partial searches stay out of page preloads');
        assert.equal(preload.status(),200);
        assert.match(preload.headers()['content-type'],/^application\/x-ndjson/);
        assert.match(preload.headers()['cache-control'],/private.*max-age=/);
        assert.equal(preload.headers()['set-cookie'],undefined);
        const frames = (await preload.text()).trim().split('\n').map(line=>JSON.parse(line));
        assert.equal(frames[0].t,'snapshot');
        assert.match(frames[0].html,/tc-guide/);
        assert.doesNotMatch(frames[0].html,/__ULTROS_BOOTSTRAP__|__RESOLVED_RESOURCES|__PENDING_RESOURCES/);
        assert.equal(new URL(tab.url()).pathname,'/help','Focus must not navigate');
        const [response] = await Promise.all([tab.waitForNavigation(), tab.keyboard.press('Enter')]);
        assert.equal(response,null);
        await tab.waitForSelector('.tc-guide');
        assert.equal(requests.filter(r=>new URL(r.url()).pathname===destination).length,1,
            'Navigation must reuse the completed Topcoat preload');
        assert.notEqual(await tab.title(),initial);
        await openDefaults();
        assert.equal(new URL(tab.url()).pathname,destination);
        assert.equal(new URL(await tab.$eval('.tc-tools .tc-mode',a=>a.href)).pathname,destination);
        assert.equal(await tab.goBack(),null);
        await tab.waitForSelector(guide);
        assert.equal(await tab.title(),initial);
        assert.equal(await tab.goForward(),null);
        await tab.waitForSelector('.tc-guide');
        assert.ok(await shell.evaluate(n=>n.isConnected));
        await shell.dispose();
        assert.equal(await tab.$('a[href="/settings"][data-topcoat-link],a.tc-mode[data-topcoat-link]'),null);

        const item = '/item/'+world+'/5057';
        await visit(item);
        for (const selector of ['#history a[href*="view=sales"]', '.tc-quality a[data-filter-quality=hq]']) {
            const [doc] = await Promise.all([tab.waitForNavigation(), tab.click(selector)]);
            assert.equal(doc,null,selector);
            await tab.waitForSelector(selector+'[aria-current=true]');
        }
        assert.equal(await tab.$eval('.tc-add-link',a=>a.dataset.listQuality),'hq');
        assert.equal(await tab.$eval('.tc-actions a[href^="/alerts"]',a=>new URL(a.href).searchParams.get('hq')),'1');
        assert.equal(await tab.$eval('.tc-tools .tc-mode',a=>new URL(a.href).searchParams.get('view')),'sales');
        assert.equal(await tab.goBack(),null);
        await tab.waitForSelector('.tc-quality a[data-filter-quality=""][aria-current=true]');
        assert.ok(await tab.$('#history a[href*="view=sales"][aria-current=true]'));

        // Keep the deliberate Classic load (including its WASM preloads)
        // separate from the beta tab's no-client-download assertion.
        const other = await tab.browserContext().newPage();
        try {
            await other.goto(tab.url(),{waitUntil:'domcontentloaded'});
            await other.waitForSelector('#tc-appearance:not([hidden])');
            await tab.setCookie({url:tab.url(),name:'TOPCOAT',value:'0',path:'/'});
            const [fallback] = await Promise.all([
                other.waitForNavigation({waitUntil:'domcontentloaded'}),
                other.click('#history a[href*="view=listings"]')
            ]);
            assert.equal(fallback.status(),200);
            assert.equal(new URL(other.url()).searchParams.get('view'),'listings');
            assert.equal(await other.$('#tc-page'),null);
        } finally {
            await other.close();
        }
    } finally {
        tab.off('request',record);
        await tab.setCookie({url:tab.url(),name:'TOPCOAT',value:'1',path:'/'});
    }
};
