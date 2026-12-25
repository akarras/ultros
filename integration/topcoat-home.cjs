const shard=require('./topcoat-shard.cjs');
const assert=require('node:assert/strict');

module.exports=async function checkHome(tab,visit,world){
    const home='/?world='+encodeURIComponent(world);
    await visit(home+'&direction=gil','market-overview');
    const active='.tc-dashboard [aria-current=true]';
    assert.equal(await tab.$eval(active,node=>node.textContent),'Movers');
    assert.equal(await tab.$eval('nav[aria-label="Rank movers"] [aria-current=true]',node=>node.textContent),'Gil');
    assert.equal(await tab.$('#tc-ticker, #tc-opportunities'),null);
    const explorer='#tc-home .tc-shortcuts a[href^="/items"]';
    const shortcutWorld=()=>tab.$eval(explorer,a=>new URL(a.href).searchParams.get('world'));
    assert.equal(await shortcutWorld(),world);
    assert.ok(await tab.$$eval('nav[aria-label="Rank movers"] a',links=>links.every(a=>a.hash==='#tc-activity-tabs')));
    const trends=await tab.$$eval('#tc-movers tbody tr',rows=>rows.map(row=>{
        const link=row.querySelector('a[href$="#market-history"]');
        if(!link)return null;
        return link.href===row.querySelector('th a').href+'#market-history' &&
            !!link.getAttribute('aria-label') && !!link.querySelector('polyline')?.getAttribute('points');
    }).filter(value=>value!==null));
    assert.ok(trends.every(Boolean),'Movers must keep item, market and quality on chart links');
    if(process.env.TEST_PRICING==='1')assert.ok(trends.length>0);
    if(await tab.$('#tc-heat')){
        await tab.click('#tc-heat summary');
        const meters=await tab.$$eval('#tc-heat meter',rows=>rows.map(m=>[m.getAttribute('aria-label').split(' ')[0],m.value]));
        assert.deepEqual(meters.map(([name])=>name),['Weapons','Tools','Armor','Items','Housing']);
        assert.ok(meters.every(([,v])=>v>=0 && v<=100));
    }
    await visit(home+'&panel=flips');
    assert.equal(await tab.$eval(active,node=>node.textContent),'Opportunities');
    assert.ok(await tab.$('#tc-activity a[href^="/flip-finder/"]'));
    assert.equal(await tab.$eval('#tc-home input[name=panel]',n=>n.value),'flips');
    assert.equal(await tab.$('#tc-ticker, #tc-movers'),null);
    assert.ok((await tab.$$('#tc-opportunities tbody tr')).length<=5);

    const refresh=tab.waitForResponse(r=>shard.args(r.request(),'sales')?.[0]===world,{timeout:12000});
    await visit(home+'&panel=sales');
    assert.equal(await tab.$eval(active,node=>node.textContent),'Live sales');
    assert.equal(await tab.$('#tc-movers, #tc-opportunities'),null);
    await tab.waitForSelector('#tc-live-status.tc-online');
    const response=await refresh;
    assert.match(response.headers()['cache-control']||'',/no-store/);
    const html=await shard.html(response);
    assert.match(html,/id="tc-ticker"/);
    assert.doesNotMatch(html,/<script|tc-page|tc-activity|tc-tools|\.wasm|\.rkyv/);
    assert.ok((await tab.$$('#tc-ticker li')).length<=8);
    assert.equal(await tab.$eval('#tc-ticker',n=>n.dataset.world),world);
    await tab.click('#tc-live-toggle');
    await tab.waitForFunction(()=>document.querySelector('#tc-live-status').textContent==='Paused');
    await tab.click('#tc-live-toggle');
    await tab.waitForSelector('#tc-live-status.tc-online');

    await tab.setJavaScriptEnabled(false);
    try {
        await visit(home+'&panel=sales');
        assert.ok(await tab.$('#tc-ticker'));
        assert.equal(await tab.$eval('#tc-live-toggle',n=>n.hidden),true);
        assert.ok(await tab.$('#tc-activity a[href*="panel=sales"]'));
        // A home-world shortcut must respect this visit's market, even
        // when that market is a data center and the home cookie differs.
        await visit(home+'&panel=flips');
        const picker='#tc-home-market [name=world]';
        const dc=await tab.$eval(picker,node=>[...node.options].find(o=>o.textContent.endsWith(' · DC')).value);
        await tab.select(picker,dc);
        const follow=selector=>Promise.all([tab.waitForNavigation({waitUntil:'domcontentloaded'}),tab.click(selector)]);
        await follow('#tc-home-market button');
        assert.equal(await tab.$eval(active,node=>node.textContent),'Opportunities');
        assert.ok(await tab.$('#tc-activity a[href="#tc-home-market"]'));
        assert.equal(await shortcutWorld(),dc);
        // Wide screens leave these out beside the same links in the sidebar.
        const viewport=tab.viewport();
        await tab.setViewport({...viewport,width:900});
        await follow(explorer);
        await tab.setViewport(viewport);
        assert.equal(await tab.$eval('#tc-explorer [name=world]:is(select)',select=>select.value),dc);
    } finally {
        await tab.setJavaScriptEnabled(true);
    }
};
