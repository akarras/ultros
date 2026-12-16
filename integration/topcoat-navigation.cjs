'use strict';
const assert = require('node:assert/strict');

// Keep instrumentation in the browser. A successful GET alone cannot tell
// whether the old document, focus, filters or chart survived the update.
module.exports = async function navigation(tab,visit,world) {
    const item = '/item/'+world+'/5057';
    const sales = '#history a[href*="view=sales"]';
    const quality = '.tc-quality a[data-filter-quality=hq]';
    const listings = '#history a[href*="view=listings"]';
    const chart = '#tc-chart-fold';
    const ready = '#tc-page[data-navigate=item]';
    const next = () => tab.waitForResponse(r=>r.request().headers()['x-ultros-navigate']==='1');
    async function follow(selector, keyboard=false) {
        if (keyboard) await tab.focus(selector);
        const [doc,response] = await Promise.all([
            tab.waitForNavigation({waitUntil:'domcontentloaded'}),next(),
            keyboard ? tab.keyboard.press('Enter') : tab.click(selector)
        ]);
        assert.equal(doc,null,selector);
        assert.equal(response.status(),200,selector);
        assert.match(response.headers()['cache-control'],/private.*no-store/);
        assert.match(response.headers()['content-type'],/^application\/json/);
        assert.equal(response.headers()['set-cookie'],undefined);
        const payload = await response.json();
        assert.doesNotMatch(payload.primary+payload.secondary+payload.deferred,/<html|<script|adsbygoogle|__ULTROS_BOOTSTRAP__|id="ultros-workspace"/);
        return payload;
    }
    await visit(item);
    await tab.waitForSelector(ready);
    const before = await tab.evaluateHandle(()=>({
        heading:document.querySelector('#overview h1'),
        shell:document.querySelector('.app-shell'),
        add:document.querySelector('.tc-add-link'),
        plot:document.querySelector('#tc-market-series'),
        menu:document.querySelector('.side-nav'),
        query:document.querySelector('#tc-find')
    }));
    await tab.$eval(chart,fold=>{ fold.open=true; });
    await tab.$eval(sales,link=>link.scrollIntoView({block:'center',behavior:'instant'}));
    const y = await tab.$eval(sales,link=>link.getBoundingClientRect().top);
    const salesData = await follow(sales,true);
    assert.match(salesData.deferred,/data-reuse="true"/);
    assert.doesNotMatch(salesData.deferred,/class="tc-plot"/);
    assert.ok(await before.evaluate(nodes=>Object.values(nodes).every(node=>node.isConnected)));
    assert.ok(await tab.$eval(chart,fold=>fold.open));
    assert.ok(await tab.$eval(sales,(a,y)=>document.activeElement===a &&
        a.getAttribute('aria-current')==='true' && Math.abs(a.getBoundingClientRect().top-y)<2,y));
    assert.equal(await tab.$eval('.tc-tools .tc-mode',a=>new URL(a.href).searchParams.get('view')),'sales');
    const high = await follow(quality);
    assert.doesNotMatch(high.deferred,/data-reuse="true"/);
    assert.ok(await before.evaluate(({add,heading,plot})=>!plot.isConnected && heading.isConnected &&
        add.isConnected && add.dataset.listQuality==='hq'));
    assert.equal(await tab.$eval('.tc-actions a[href^="/alerts"]',a=>new URL(a.href).searchParams.get('hq')),'1');
    assert.ok(await tab.$eval(quality,a=>document.activeElement===a));
    await before.dispose();
    const selected = '.tc-quality [aria-current=true]';
    const traverse = async (forward,quality)=>{
        const old=await tab.$(selected);
        const response = await (forward ? tab.goForward() : tab.goBack());
        assert.equal(response,null);
        await tab.waitForFunction((old,sel,value)=>!old.isConnected &&
            document.querySelector(sel)?.dataset.filterQuality===value,{},old,selected,quality);
        await old.dispose();
    };
    await traverse(false,'');
    await traverse(true,'hq');

    const address=tab.url();
    await tab.$eval('#listings a[href="#overview"]',a=>a.click());
    await tab.waitForFunction(()=>location.hash==='#overview');
    await tab.goBack();
    assert.equal(tab.url(),address);
    assert.equal(await tab.$eval(selected,a=>a.dataset.filterQuality),'hq');

    // Hold an already-complete response. The initiating control can be
    // canceled, and a late completion cannot overwrite a newer filter.
    const hold = async () => {
        await tab.evaluate(()=>{
            const send=window.fetch;
            window.fetch=async(...args)=>{
                if(!new Headers(args[1]?.headers).has('X-Ultros-Navigate'))return send(...args);
                window.fetch=send;
                const response=await send(...args);
                await new Promise(release=>window.finishUpdate=release);
                return response;
            };
        });
        await tab.click(listings);
        await tab.waitForFunction(()=>window.finishUpdate && document.querySelector('#history [aria-busy=true]'));
        assert.equal(tab.url(),address);
        assert.ok(await tab.$eval(sales,a=>a.getAttribute('aria-current')==='true' && a.getClientRects().length));
    };
    const release = () => tab.evaluate(async()=>{
        window.finishUpdate();
        delete window.finishUpdate;
        await new Promise(done=>requestAnimationFrame(()=>requestAnimationFrame(done)));
    });
    await hold();
    await tab.keyboard.press('Escape');
    await release();
    assert.equal(tab.url(),address);
    assert.equal(await tab.$('#tc-page[data-updating]'),null);
    await hold();
    await follow('.tc-quality a[data-filter-quality=nq]');
    await release();
    assert.equal(await tab.$eval(selected,a=>a.dataset.filterQuality),'nq');
    assert.equal(await tab.$eval(sales,a=>a.getAttribute('aria-current')),'true');

    // Changing accounts in a second tab needs a fresh toolbar and picker.
    const conflict = await tab.evaluate(async()=>{
        const response = await fetch(location.href,{headers:{'X-Ultros-Navigate':'1','X-Ultros-Viewer':'different'}});
        return [response.status,await response.text()];
    });
    assert.deepEqual(conflict,[409,'']);
    await tab.evaluate(()=>{
        const send = window.fetch;
        window.fetch = (url,options)=>{
            if (options?.headers?.['X-Ultros-Navigate']) options.headers['X-Ultros-Viewer']='changed';
            return send(url,options);
        };
    });
    const [documentResponse] = await Promise.all([
        tab.waitForNavigation({waitUntil:'domcontentloaded'}),tab.click(listings)
    ]);
    assert.equal(documentResponse.status(),200);
    assert.equal(documentResponse.headers()['x-ultros-renderer'],'server');
    assert.equal(new URL(tab.url()).searchParams.get('view'),'listings');
    assert.equal(new URL(tab.url()).searchParams.get('quality'),'nq');
};
