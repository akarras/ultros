const assert=require('node:assert/strict');

module.exports=async function checkHome(tab,visit,world){
    const home='/?world='+encodeURIComponent(world);
    await visit(home+'&direction=gil','market-overview');
    const active='.tc-dashboard [aria-current=true]';
    assert.equal(await tab.$eval(active,node=>node.textContent),'Movers');
    assert.equal(await tab.$eval('nav[aria-label="Rank movers"] [aria-current=true]',node=>node.textContent),'Gil');
    assert.equal(await tab.$('#tc-ticker, #tc-opportunities'),null);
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

    const endpoint='/market-beta/sales/'+encodeURIComponent(world);
    const refresh=tab.waitForResponse(response=>new URL(response.url()).pathname===endpoint,{timeout:12000});
    await visit(home+'&panel=sales');
    assert.equal(await tab.$eval(active,node=>node.textContent),'Live sales');
    assert.equal(await tab.$('#tc-movers, #tc-opportunities'),null);
    await tab.waitForSelector('#tc-live-status.tc-online');
    const response=await refresh;
    assert.match(response.headers()['cache-control']||'',/no-store/);
    assert.match(response.headers()['content-type'],/^text\/plain/);
    const html=await response.text();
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
    } finally {
        await tab.setJavaScriptEnabled(true);
    }
};
