const assert = require('node:assert/strict');
const followPage = require('./topcoat-follow.cjs');

// Selecting a price statistic must not replace the raw listing in the
// same row. Confirm both the chosen value and dependent amounts.
module.exports = async function priceSignals(tab, visit, world) {
    const grid = '#tc-trades tbody tr';
    const rows = () => tab.$$eval(grid, items => items.map(row => ({
        item: row.querySelector('th').dataset.listItem,
        ...Object.fromEntries([...row.querySelectorAll('td[data-field]')].map(c =>
            [c.dataset.field, c.textContent.trim().replaceAll(',','').replace('−','-')]))
    })));
    const model = '#tc-model';
    const field = name=>model+' [name="'+name+'"]';
    const value = name=>tab.$eval(field(name), n=>n.value);
    const submit = () => followPage(tab,model+' button');
    await visit('/vendor-resale/'+world+'?v=1&next-sale=7d&roi=100&profit=1000&sort=profit&show-suspicious=false');
    const applied = await tab.$eval('#tc-filter-fold [name=gf]',input=>JSON.parse(input.value));
    assert.deepEqual(applied.sale_time,{op:'lt',value:'604800'});
    assert.equal(await tab.$eval('#tc-filter-fold [name=suspicious]',n=>n.checked),false);
    await visit('/venture-analyzer/'+world+'?v=1&jobs=BTN,MIN&revenue=sale-avg&sort=avg-price&filter-outliers=true');
    assert.equal(await value('revenue'),'sale-avg');
    assert.equal(await value('reward'),'any');
    assert.ok(await tab.$eval(field('outliers'), n=>n.checked));
    assert.equal(await tab.$eval('#tc-filter-fold [name=tax]',n=>n.value),'0');
    const jobs = () => tab.$$eval('#tc-filter-fold [name=retainer-job]:checked',inputs=>inputs.map(n=>n.value));
    assert.deepEqual(await jobs(),['BTN','MIN']);
    assert.equal(await tab.$eval('#tc-analysis a[aria-label="Advanced table · Classic"]',a=>new URL(a.href).searchParams.get('sort')),'avg-price');
    await tab.$eval('#tc-filter-fold [name=retainer-job][value=FSH]',n=>n.click());
    await tab.$eval('#tc-filter-fold [name=retainer-job][value=BTN]',n=>n.click());
    await Promise.all([tab.waitForNavigation({waitUntil:'domcontentloaded'}),
        tab.$eval('#tc-filter-fold form',form=>form.requestSubmit())]);
    assert.deepEqual(await jobs(),['MIN','FSH']);
    assert.equal(await tab.$eval('#tc-analysis a[aria-label="Advanced table · Classic"]',a=>new URL(a.href).searchParams.get('jobs')),'MIN,FSH');
    await visit('/fc-crafting-analyzer/'+world+'?v=1&complete-prices=true&cost-basis=sale-min&shards-exclude=false&sort=velocity');
    assert.equal(await value('cost-basis'),'sale-min');
    assert.equal(await value('crystals'),'1');
    assert.equal(await tab.$eval(field('partial'),n=>n.checked),false);
    // Start from a bare beta URL so neither the test nor a saved classic
    // flag masks a different default. Exercise both native form states.
    const checkWarnings = async hide=>{
        assert.equal(await tab.$eval(field('suspicious'),n=>n.checked),hide);
        const full = new URL(await tab.$eval('#tc-analysis a[aria-label="Advanced table · Classic"]',a=>a.href));
        assert.equal(full.searchParams.get('hide-suspicious'),String(hide));
    };
    await visit('/recipe-analyzer/'+world+'?job=BSM');
    await checkWarnings(false);
    for(const hide of [true,false]){
        if(!await tab.$eval(model+' summary',n=>n.getClientRects().length)) await tab.click('#tc-filter-fold summary');
        if(!await tab.$eval(model,n=>n.open)) await tab.click(model+' summary');
        await tab.click(field('suspicious'));
        await submit();
        assert.equal(new URL(tab.url()).searchParams.get('suspicious'),hide ? '0' : null);
        await checkWarnings(hide);
    }
    // A select named "method" shadows the form's method property.
    await visit('/leve-analyzer/'+world+'?method=market');
    if(!await tab.$eval(model,n=>n.open))await tab.click(model+' summary');
    await tab.select(field('method'),'craft');
    await submit();
    assert.equal(new URL(tab.url()).searchParams.get('method'),'craft');
    if (process.env.TEST_PRICING !== '1') return;
    // A multi-world estimate must open the board for the quoted offer.
    for (const [tool,query] of [
        ['leve-analyzer','buy=datacenter&method=market&metrics=cost,market-listing,market-world'],
        ['venture-analyzer','sell-scope=region&metrics=price,market-listing,market-world&rank=market-world&dir=asc']
    ]) {
        await visit('/'+tool+'/'+world+'?'+query);
        const links=await tab.$$eval(grid,items=>items.map(row=>[
            row.querySelector('[data-field="market-world"]').textContent.trim(),
            row.querySelector('th a').href,
            row.querySelector('td:last-child a').href
        ]));
        assert.ok(links.some(([name])=>name!=='—' && name!==world),tool+' needs a listing on another world');
        for (const [name,item,action] of links) {
            assert.equal(new URL(item).pathname.split('/')[2], name==='—'?world:name);
            assert.equal(item,action);
        }
    }
    const sales='/recipe-analyzer/'+world+'?job=BSM&revenue=sale-min&window=7&metrics=cost,price,tax,profit,profit_per_day,roi';
    await visit(sales);
    const batch=await rows();
    assert.ok(batch.every(r=>r.roi==='—' || Number(r.roi.replace('%',''))<=100000));
    const missing=batch.findIndex(r=>r.profit==='—');
    if (missing!==-1) {
        for (const r of batch.slice(missing)) {
            assert.ok(Number.isInteger(Number(r.cost)));
            for (const field of ['price','tax','profit','profit_per_day','roi']) assert.equal(r[field],'—');
        }
    }
    for(const key of ['profit','roi']){
        await visit(sales+'&'+key+'=0');
        const priced=await rows();
        assert.ok(priced.length && priced.every(r=>r.profit!=='—' && r.roi!=='—'),
            'An explicit zero '+key+' threshold excludes unknown returns');
    }

    await visit('/recipe-analyzer/'+world+'?job=BSM&revenue=sale-median&cost-basis=sale-avg&window=30&roi=100001');
    assert.equal((await rows()).length,0,'The recipe threshold uses the same ceiling as the grid');
    assert.match(await tab.$eval('#tc-results h2',n=>n.textContent.trim()),/^0\b/);
    const capped=await tab.evaluate(async()=>{
        const link=new URL('/market-beta/recipe-analyzer/export.csv'+location.search,location.href);
        link.searchParams.set('world',location.pathname.split('/').at(-1));
        const res=await fetch(link);
        return [res.status,(await res.text()).trim().split(/\r?\n/).length];
    });
    assert.deepEqual(capped,[200,1],'An impossible return filter exports only the header');
    if (process.env.TEST_SPARSE_WORLD) {
        await partialCosts(tab,visit,process.env.TEST_SPARSE_WORLD,rows);
    }
    const hasMedian = encodeURIComponent(JSON.stringify({'market-sale-median':{op:'present',value:''}}));
    for (const [tool,fields] of [
        ['vendor-resale','cost,tax,profit,basis'],
        ['venture-analyzer','qty,value,basis'],
        ['fc-crafting-analyzer','cost,profit,missing'],
    ]) {
        const extras = tool==='fc-crafting-analyzer' ? '&cost-basis=listing-min' : '&suspicious=1&tax=0';
        const path = '/'+tool+'/'+world+'?profit=0&metrics=price,market-listing,market-sale-median,'+
            fields+'&rank=market-sale-median&window=7&gf='+hasMedian+extras;
        await visit(path);
        const offers = await rows();
        assert.ok(offers.length, tool+' requires at least one listed item with sales');
        for (const row of offers) assert.equal(row.price,row['market-listing']);
        if (!await tab.$eval(model,n=>n.open)) await tab.click(model+' summary');
        await tab.select(field('revenue'),'sale-median');
        await submit();
        const current = await rows();
        assert.ok(current.length,tool+' sale window');
        assert.equal(await value('revenue'),'sale-median');
        assert.equal(await value('window'),'7');
        assert.ok(current.some(row=>row.price!==row['market-listing']),tool+' fixture must distinguish signals');
        for (const row of current) {
            assert.equal(row.price, row['market-sale-median'],tool+' item '+row.item);
            if (row.basis) assert.equal(row.basis,'Median sale');
            if (tool==='vendor-resale') assert.equal(row.tax,'0');
            if (tool==='fc-crafting-analyzer') assert.equal(row.missing,'0');
            if (tool==='venture-analyzer') {
                assert.equal(Number(row.value), Number(row.qty)*Number(row.price));
            } else {
                assert.equal(Number(row.profit),Number(row.price)-Number(row.cost));
            }
        }
        const csv=new URL(await tab.$eval('.tc-export-all',a=>a.href));
        assert.equal(csv.searchParams.get('revenue'),'sale-median');
        assert.equal(csv.searchParams.get('gf'),decodeURIComponent(hasMedian));
    }
    const leve = '/leve-analyzer/'+world+'?profit=-99999999&hq=0&buy=world&window=7&'+
        'metrics=qty,cost,market,craft,profit,reward,items,gil,market-listing,market-sale-median&'+
        'cost-basis=sale-median&rank=market-sale-median';
    await visit(leve+'&method=market&gf='+hasMedian);
    const bought=await rows();
    assert.ok(bought.length, 'leve fixture needs priced turn-ins with recorded sales');
    assert.ok(bought.some(r=>r['market-listing']!==r['market-sale-median']));
    for (const r of bought) {
        assert.equal(Number(r.market),Number(r.qty)*Number(r['market-sale-median']));
        assert.equal(r.cost,r.market);
        assert.equal(Number(r.reward),Number(r.items)+Number(r.gil));
        assert.equal(Number(r.profit),Number(r.reward)-Number(r.cost));
    }
    await tab.select(field('method'),'craft');
    await submit();
    const crafted=await rows();
    assert.ok(crafted.length,'craft-only must have priced leve batches');
    for (const r of crafted) {
        assert.notEqual(r.craft,'—');
        assert.equal(r.cost,r.craft);
    }
    await visit(leve+'&method=best');
    const best=await rows();
    assert.ok(best.length);
    for (const r of best) {
        const options=[r.craft,r.market].filter(x=>x!=='—').map(Number);
        assert.equal(Number(r.cost),Math.min(...options));
    }
    const scrip='/scrip-sources/'+world+'?scrip=PurpleCrafters&buy=world&cost-basis=sale-median&'+
        'metrics=source,amount,cost,efficiency,missing,fallback&window=7';
    await visit(scrip);
    const priced=await rows();
    assert.ok(priced.length);
    assert.ok(priced.some(r=>r.fallback==='Yes'));
    for (const r of priced) {
        assert.equal(r.missing,'0');
        assert.ok(Math.abs(Number(r.efficiency) - Number(r.cost)/Number(r.amount)) < .051);
    }
    await tab.click(field('partial'));
    await submit();
    assert.ok(await tab.$eval(field('partial'),input=>input.checked));
    assert.equal(new URL(await tab.$eval('.tc-export-all',a=>a.href)).searchParams.get('partial'),'1');
    const place='/recipe-analyzer/'+world+'?v=1&buy-scope=region&sell-scope=datacenter&hide-suspicious=false&cols=listing-world,listing-dc,market-world';
    await visit(place);
    const results=await rows();
    const match=results.find(r=>r.listing_world!=='—' && r['market-world']!=='—' && r.listing_world!==world);
    if (match) {
        await visit(place+'&listing-world='+encodeURIComponent(match.listing_world));
        const filtered=await rows();
        assert.ok(filtered.length);
        assert.ok(filtered.every(r=>r.listing_world===match.listing_world && r.listing_dc===match.listing_dc));
        assert.ok(filtered.some(r=>r['market-world']===world));
    }
};

// A buying world with sparse materials and a populated selling DC gives
// both complete crafts and partial estimates. This is fixture-dependent.
async function partialCosts(tab, visit, world, rows) {
    const path='/recipe-analyzer/'+encodeURIComponent(world)+
        '?job=BSM&buy=world&sell-scope=datacenter&profit=1&metrics=cost,profit,missing';
    await visit(path);
    const count=()=>tab.$eval('#tc-results h2',n=>parseInt(n.textContent.replaceAll(',',''),10));
    const message=()=>tab.$eval('.tc-estimates',n=>n.textContent);
    const toggle=async()=>Promise.all([
        tab.waitForNavigation({waitUntil:'load'}),
        tab.click('.tc-estimates a'),
    ]);
    const complete=await count();
    const hidden=parseInt((await message()).replaceAll(',',''),10);
    assert.ok(complete>0 && hidden>0, 'TEST_SPARSE_WORLD needs complete and partially priced Blacksmith recipes');
    assert.ok((await rows()).every(r=>r.missing==='0'));
    await toggle();
    assert.equal(new URL(tab.url()).hash,'#tc-results');
    assert.equal(await count(),complete+hidden);
    assert.match(await message(),/inflate profit/);
    assert.equal(new URL(tab.url()).searchParams.get('partial'),'1');
    assert.equal(await tab.$eval('#tc-model [name=partial]',n=>n.checked),true);
    const csv=await tab.$eval('.tc-export-all',async link=>{
        const response=await fetch(link.href);
        if(!response.ok) throw Error('Export failed '+response.status);
        return response.text();
    });
    assert.match(csv,/Unpriced inputs/);
    assert.match(csv,/Partial · \d+ unpriced input/);
    await toggle();
    assert.equal(await count(),complete);
    assert.equal(new URL(tab.url()).searchParams.has('partial'),false);
    const filter=encodeURIComponent(JSON.stringify({missing:{op:'gte',value:'1'}}));
    await visit(path+'&gf='+filter);
    assert.equal(await count(),0);
    assert.equal(parseInt((await message()).replaceAll(',',''),10),hidden);
    await toggle();
    assert.equal(await count(),hidden);
    const estimates=await rows();
    assert.ok(estimates.length && estimates.every(r=>Number(r.missing)>0));
    assert.ok(await tab.$$eval('#tc-trades tbody tr',trs=>trs.every(tr=>
        tr.querySelector('th small .tc-caution')?.textContent.includes('Partial') &&
        tr.dataset.note.includes('unpriced input'))));
    const viewport=tab.viewport();
    try {
        await tab.setViewport({width:320,height:840,isMobile:true,hasTouch:true});
        await tab.setJavaScriptEnabled(false);
        const native=new URL(path,tab.url());
        if(complete>40) native.searchParams.set('page','2');
        await tab.goto(native.href,{waitUntil:'load',timeout:60000});
        assert.equal(await count(),complete);
        for(const expected of [complete+hidden,complete]){
            assert.ok(await tab.$eval('.tc-estimates a',n=>{
                const rect=n.getBoundingClientRect();
                return rect.height>=44 && rect.right<=innerWidth && rect.left>=0;
            }));
            await toggle();
            const target=new URL(tab.url());
            assert.equal(target.hash,'#tc-results');
            assert.equal(target.searchParams.get('job'),'BSM');
            assert.equal(target.searchParams.get('buy'),'world');
            assert.equal(target.searchParams.has('page'),false);
            assert.equal(await count(),expected);
        }
    } finally {
        await tab.setJavaScriptEnabled(true);
        await tab.setViewport(viewport);
    }
    console.log('Recipe material prices verified on',world,complete,'complete and',hidden,'partial');
}
