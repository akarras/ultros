const assert = require('node:assert/strict');

module.exports = async function itemSources(tab, visit, world) {
    const item = id => '/item/'+world+'/'+id;
    const details = '#tc-item-details:popover-open';
    const nextPage = async selector=>Promise.all([tab.waitForNavigation({waitUntil:'domcontentloaded'}),tab.click(selector)]);
    await visit(item(38890));
    await tab.click('.tc-detail-toggle');
    await tab.waitForSelector(details);
    const stats = await tab.$$eval(details+' tbody tr',rows=>rows.map(r=>[
        r.querySelector('summary')?.textContent||r.cells[0].textContent,
        Number(r.cells[1].textContent),Number(r.cells[2].textContent),
    ]));
    assert.ok(stats.some(([key,nq,hq])=>key==='Craftsmanship' && nq>0 && hq>nq));
    assert.ok(stats.some(([key,nq,hq])=>key==='Control' && nq>0 && hq>nq));
    assert.ok(await tab.$(details+' a[href="https://universalis.app/market/38890"]'));
    assert.ok(await tab.$(details+' a[href="https://garlandtools.org/db/#item/38890"]'));
    await tab.keyboard.press('Escape');
    await tab.waitForSelector(details,{hidden:true});
    await visit(item(5057)+'?view=sources#exchange-sources');
    assert.match(await tab.$eval('#exchange-sources',n=>n.innerText),/Amalj'ok Exchange/);
    assert.ok(await tab.$('#exchange-sources .tc-cost-item a[href$="/21076"]'));
    await tab.setJavaScriptEnabled(false);
    try {
        await visit(item(39595)+'?view=sources#exchange-sources');
        const vendor = '#exchange-sources .tc-reward-npc:has(a[href="/npc/1001617#tc-locations"])';
        await tab.click('#exchange-sources .tc-issuers:has(a[href="/npc/1001617#tc-locations"]) > summary');
        const label = await tab.$eval(vendor+' > p', p => p.innerText);
        assert.match(label,/^[\d,]+ other items sold or exchanged$/);
        assert.ok(Number.parseInt(label.replaceAll(',',''),10)>100, label);

        await visit(item(2)+'?view=sources#leve-sources');
        const cards='#leve-sources article';
        assert.equal(await tab.$$eval(cards,els=>els.length),16);
        const first=await tab.$eval(cards+' h3',n=>n.textContent);
        await tab.click(cards+' .tc-issuers > summary');
        await tab.click(cards+' .tc-map > summary');
        await tab.waitForFunction(s=>document.querySelector(s)?.naturalWidth>0,{},cards+' .tc-map img');
        assert.ok(await tab.$(cards+' .tc-reward-npc a[href^="/npc/"]'));
        assert.doesNotMatch(await tab.$eval(cards,n=>n.innerText),/other items sold or exchanged/);
        await nextPage('#leve-sources .tc-pager a:last-child');
        assert.equal(new URL(tab.url()).searchParams.get('leve-page'),'2');
        assert.notEqual(await tab.$eval(cards+' h3',n=>n.textContent),first);
        await tab.click('.tc-detail-toggle');
        assert.equal(await tab.$(details+' table'),null);
    } finally {
        await tab.setJavaScriptEnabled(true);
    }
};
