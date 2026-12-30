'use strict';
const assert = require('node:assert/strict');
const follow = require('./topcoat-follow.cjs');

// A document load and a Topcoat render should produce the same page. Check
// the actual wire protocol as well as the rendered result and the URL.
module.exports = async function navigation(tab, visit, world) {
    // Focus a guide outside the three prepared at idle so the request
    // actually runs while a partial search is in the toolbar.
    const destination = '/help/recipe-analyzer';
    const guide = '.tc-guide-grid a[href="'+destination+'"][data-topcoat-link=intent]';
    const runtime = request => request.headers()['x-topcoat-runtime'] === 'true';
    const requests = [];
    const record = request => { if (runtime(request)) requests.push(request); };
    tab.on('request',record);
    // The suite browses with Data Saver on, which turns preloading off.
    const {identifier} = await tab.evaluateOnNewDocument(() => { delete navigator.connection; });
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
        assert.ok(!requests.some(r=>new URL(r.url()).pathname===destination));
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
        assert.equal(await tab.$('a[href="/settings"][data-topcoat-link],a.tc-mode[data-topcoat-link]'),null);
        await follow(tab,'.side-nav-brand-link');
        await tab.waitForSelector('#tc-home');
        assert.equal(await tab.$eval('#tc-find',n=>n.value),'');

        // Hold the search so even a fast local server exercises feedback.
        // The current page stays usable until the results are ready.
        await tab.evaluate(()=>{
            const fetchPage = window.fetch;
            window.fetch = async (url,options) => {
                if (new URL(url,location.href).searchParams.get('search')==='Iron Ingot' &&
                    new Headers(options?.headers).has('X-Topcoat-Runtime')) {
                    window.fetch = fetchPage;
                    await new Promise(resolve=>window.resumeSearch=resolve);
                }
                return fetchPage(url,options);
            };
        });
        await tab.type('#tc-find','Iron Ingot');
        await tab.keyboard.press('Enter');
        await tab.waitForSelector('#main-content[aria-busy=true] #tc-home');
        assert.equal(new URL(tab.url()).pathname,'/');
        await tab.evaluate(()=>window.resumeSearch());
        await tab.waitForSelector('#main-content:not([aria-busy]) #tc-search-results');
        assert.equal(new URL(tab.url()).search,'?search=Iron+Ingot');
        await follow(tab,'#tc-search-results nav a[href*="q=Iron"]');
        const field = '#tc-filters [name=q]';
        await tab.$eval(field,n=>n.value='Steel');
        await tab.focus(field);
        await tab.keyboard.press('Enter');
        await tab.waitForFunction(()=>new URL(location.href).searchParams.get('q')==='Steel');
        assert.equal(await tab.goBack(),null);
        await tab.waitForFunction(s=>document.querySelector(s)?.value==='Iron Ingot',{},field);
        assert.equal(await tab.goForward(),null);
        await tab.waitForFunction(s=>document.querySelector(s)?.value==='Steel',{},field);
        assert.ok(await shell.evaluate(n=>n.isConnected));
        await shell.dispose();

        const viewport = tab.viewport();
        try {
            await tab.setViewport({width:390,height:844});
            // Like Classic, a plain link brings the last filters back.
            const items='.mobile-bar a[href="/items"]';
            await tab.click(items);
            await tab.waitForFunction(()=>new URLSearchParams(location.search).get('q')==='Steel' && new URLSearchParams(location.search).get('page')==='1' &&
                !document.querySelector('#main-content[aria-busy]'));
            assert.equal(await tab.$eval(field,n=>n.value),'Steel');
            // Without a last view it opens every item.
            await tab.deleteCookie({name:'ultros_tc_last_items',url:new URL('/items',tab.url()).href,path:'/items'});
            await follow(tab,items);
            assert.equal(new URL(tab.url()).search,'');
            assert.equal(await tab.$eval(field,n=>n.value),'');
        } finally {
            await tab.setViewport(viewport);
        }

        // A failed runtime request should fall back to the original GET,
        // preserving special characters and the entire submitted query.
        await tab.evaluate(()=>{
            const fetchPage = window.fetch;
            window.fetch = (url,options) => new Headers(options?.headers).has('X-Topcoat-Runtime')
                ? Promise.reject(new TypeError('Offline')) : fetchPage(url,options);
        });
        const [reload] = await Promise.all([
            tab.waitForNavigation({waitUntil:'domcontentloaded'}),
            tab.$eval('#tc-find',input=>{
                input.value='Iron & Steel';
                input.form.requestSubmit();
            })
        ]);
        assert.equal(reload.request().method(),'GET');
        assert.equal(reload.status(),200);
        assert.equal(new URL(tab.url()).search,'?search=Iron+%26+Steel');

        // Without a connection the page stays, says so, and offers a retry.
        await visit('/help');
        await tab.waitForSelector('#tc-appearance:not([hidden])');
        const kept = await tab.$('#ultros-workspace');
        const retry = '.tc-toast-item button';
        await tab.evaluate(()=>{
            const fetchPage = window.fetch;
            window.fetch = () => Promise.reject(new TypeError('Offline'));
            window.reconnect = () => { window.fetch = fetchPage; };
        });
        await tab.click(guide);
        await tab.waitForSelector(retry,{visible:true});
        assert.equal(new URL(tab.url()).pathname,'/help');
        assert.equal(await tab.$('#main-content[aria-busy]'),null);
        await tab.click(retry);
        // The press removed the first message. This is the second failure.
        await tab.waitForSelector(retry,{visible:true});
        await tab.evaluate(()=>window.reconnect());
        await tab.click(retry);
        await tab.waitForSelector('.tc-guide');
        assert.equal(new URL(tab.url()).pathname,destination);
        assert.equal(await tab.$('.tc-toast-item'),null);
        assert.ok(await kept.evaluate(n=>n.isConnected),'A retry keeps the document');
        // Exercise a cache miss. Back can already have a usable copy of
        // Help when the connection drops. Reconnection retries the read.
        await tab.setOfflineMode(true);
        try {
            await tab.evaluate(()=>{
                dispatchEvent(new Event('topcoat:invalidate-prefetches'));
                history.back();
            });
            await tab.waitForSelector(retry,{visible:true});
            assert.ok(await tab.$('.tc-guide'),'The page on screen survives');
        } finally {
            await tab.setOfflineMode(false);
        }
        await tab.waitForSelector(guide);
        assert.equal(new URL(tab.url()).pathname,'/help');
        assert.ok(await kept.evaluate(n=>n.isConnected));
        await kept.dispose();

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
        await tab.removeScriptToEvaluateOnNewDocument(identifier);
        await tab.setCookie({url:tab.url(),name:'TOPCOAT',value:'1',path:'/'});
    }
};
