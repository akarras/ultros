const assert = require('node:assert/strict');

// TEST_AUTH=1 exercises an empty account. TEST_SELLER also checks the
// signed-in profile against the local database's own private API. Opening a
// confirmation here must never change the player's consent or delete data.
async function checkGil(tab,visit) {
    await visit('/profile/gil','gil-history');
    const summary = await tab.evaluate(async()=>{
        const response=await fetch('/api/v1/user/gil/dashboard?range=30d&limit=40');
        if (!response.ok) throw new Error('Private gil API failed');
        return response.json();
    });
    const report=await tab.evaluate(()=>({
        total:document.querySelector('#tc-balances .tc-verdict strong')?.textContent,
        events:[...document.querySelectorAll('#tc-ledger tr[data-category]')].map(r=>r.dataset.category),
        quantities:[...document.querySelectorAll('#tc-ledger tr[data-category]')].map(r=>
            r.querySelector('th a > span')?.textContent.match(/ × ([0-9,]+)/)?.[1] ?? null),
        people:document.querySelectorAll('#tc-characters tr[data-character]').length,
        next:!!document.querySelector('#tc-ledger a[rel=next]'),
        noindex:document.querySelector('meta[name=robots]')?.content
    }));
    assert.match(report.noindex,/noindex/);
    assert.equal(report.people,summary.characters.length);
    assert.equal(report.next,summary.has_more_events);
    assert.deepEqual(report.events,summary.events.map(e=>e.category));
    assert.deepEqual(report.quantities,summary.events.map(e=>
        e.item_id != null && e.quantity != null ? e.quantity.toLocaleString('en-US') : null),
        'Known single-item sales must stay distinct from sales with an unknown quantity');
    if (!report.people) {
        assert.ok(await tab.$('#tc-ledger a[href="/plugin"]'));
        assert.equal(await tab.$('#tc-balances form, #tc-ledger form'),null);
    }
    if (summary.has_data) {
        assert.equal(report.total,summary.total_gil.toLocaleString('en-US'));
        const plots=await tab.$$('#tc-wallet-charts svg.tc-plot');
        for (const plot of plots) {
            await tab.waitForFunction(node=>node.getAttribute('role')==='slider',{},plot);
            await plot.evaluate(node=>node.focus());
            await tab.keyboard.press('Home');
            const [reading,label,first]=await plot.evaluate(node=>[
                node.parentElement.querySelector('output').textContent,
                node.getAttribute('aria-valuetext'),
                node.parentElement.querySelector('ol li').textContent,
            ]);
            assert.equal(label,first);
            assert.equal(reading,first);
        }
        const series=await tab.$('#tc-wallet-charts [data-series=total]');
        if (series) {
            const href=await series.evaluate(n=>n.getAttribute('href'));
            await visit('/profile/gil'+href);
            assert.ok(await tab.$('#tc-wallet-charts [data-series=total][data-hidden=true]'));
            assert.equal(await tab.$('#tc-wallet-charts polyline.tc-alt-total'),null);
            await tab.click('#tc-balances input[name=include_transfers]');
            await require('./topcoat-follow.cjs').landed(tab,()=>tab.click('#tc-balances button'),'hidden series');
            assert.equal(new URL(tab.url()).searchParams.get('hide'),'total');
            assert.ok(await tab.$('#tc-wallet-charts [data-series=total][data-hidden=true]'));
            // A native submission can carry the account filter into a chart
            // with one line and no legend controls.
            const character=summary.character_series.find(c=>c.points.length);
            await visit('/profile/gil?hide=total&character_id='+character.character_id);
            assert.ok(await tab.$('#tc-wallet-charts polyline.tc-alt-total'));
        }
    }
    if (summary.characters.length) {
        const consent = '#tc-consent';
        let writes=0;
        const listener=req=>{
            if (req.url().includes('/api/v1/user/gil') && req.method()!=='GET') writes++;
        };
        tab.on('request',listener);
        try {
            for (const intent of ['delete','all']) {
                const button=await tab.waitForSelector('[data-consent="'+intent+'"]',{visible:true});
                await button.click();
                await tab.waitForSelector(consent+'[open]');
                assert.equal(await tab.evaluate(()=>document.activeElement.value),'cancel');
                await tab.keyboard.press('Enter');
                await tab.waitForSelector(consent+'[open]',{hidden:true});
            }
        } finally {tab.off('request',listener);}
        assert.equal(writes,0);
    }
    if (summary.has_more_events) {
        const expected=await tab.evaluate(async()=>(await (await fetch(
            '/api/v1/user/gil/dashboard?range=30d&limit=40&offset=40'
        )).json()).events.map(e=>e.category));
        await visit('/profile/gil?page=2#tc-ledger');
        assert.deepEqual(await tab.$$eval('#tc-ledger tr[data-category]',rows=>rows.map(n=>n.dataset.category)),expected);
    }
    if (summary.events.length) {
        const category=summary.events[0].category;
        await visit('/profile/gil?category='+category+'#tc-ledger');
        const categories=await tab.$$eval('#tc-ledger tr[data-category]',rows=>rows.map(n=>n.dataset.category));
        assert.ok(categories.length && categories.every(value=>value===category));
        const event=summary.events[0];
        await visit('/profile/gil?category='+category+'&q='+encodeURIComponent(event.character_name)+'&page=2&hide=total');
        await tab.waitForSelector('[data-consent=delete]',{visible:true});
        await tab.select('#tc-balances select[name=character_id]',event.character_id);
        await tab.click('#tc-balances input[name=include_transfers]');
        await require('./topcoat-follow.cjs').landed(tab,()=>tab.click('#tc-balances button'),'balances');
        const scope=new URL(tab.url()).searchParams;
        assert.equal(scope.get('category'),category);
        assert.equal(scope.get('q'),event.character_name);
        assert.equal(scope.get('character_id'),event.character_id);
        assert.equal(scope.get('include_transfers'),'true');
        assert.equal(scope.has('page'),false);
        assert.equal(scope.has('hide'),false);
        assert.ok(await tab.$('#tc-ledger tr[data-category]'));
        await visit('/profile/gil?category=retainer_transfer#tc-ledger');
        assert.ok(await tab.$('#tc-ledger a[href*="include_transfers=true"]'));
        await visit('/profile/gil?q=%25%3Cimg%20src%3Dmissing%3E#tc-ledger');
        assert.equal(await tab.$('#tc-ledger tbody tr, #tc-ledger img'),null);
    }
}
module.exports={checkGil};
