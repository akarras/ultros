const assert=require('node:assert/strict');

module.exports=async function explorer(tab,visit,world) {
    const path='/items?world='+encodeURIComponent(world);
    const state=()=>tab.$$eval('#tc-explorer tbody tr:first-child td',cells=>cells.map(c=>c.dataset.column));
    const submit=async selector=>{
        await Promise.all([tab.waitForNavigation({waitUntil:'domcontentloaded'}),tab.click(selector)]);
    };
    const choose='#tc-explorer .tc-pick';
    const apply='#tc-columns button[type=submit]';
    const box=id=>'#tc-columns [name=metrics][value="'+id+'"]';
    await visit(path+'&cols=hq,vendor&q=iron');
    assert.deepEqual(await state(),['NQ','HQ','Vendor']);
    await tab.click(choose);
    const move='[aria-label="Move HQ up"]';
    await tab.waitForSelector(move,{visible:true});
    await tab.focus(move);
    await tab.keyboard.press('Enter');
    await tab.click(box('vendor'));
    await tab.click(box('world'));
    await submit(apply);
    assert.deepEqual(await state(),['HQ','NQ','Best world']);
    let params=new URL(tab.url()).searchParams;
    assert.equal(params.get('q'),'iron');
    assert.equal(params.has('cols'),false);
    assert.deepEqual(params.getAll('metrics'),['hq','price','world']);
    await submit('#tc-explorer thead th:nth-child(2) a');
    assert.deepEqual(await state(),['HQ','NQ','Best world']);
    params=new URL(tab.url()).searchParams;
    assert.equal(params.get('sort'),'hq');
    assert.equal(params.get('metrics'),'hq,price,world');
    await tab.$eval('#tc-filter-fold',fold=>fold.open=true);
    await tab.type('.tc-filters [name=min-ilvl]','1');
    await submit('.tc-filters button[type=submit]');
    assert.deepEqual(await state(),['HQ','NQ','Best world']);
    const viewport=tab.viewport();
    try {
        for(const width of [320,390]) {
            await tab.setViewport({width,height:780,isMobile:true,hasTouch:true});
            await visit(path+'&metrics=hq,price,world&q=iron');
            const geometry=await tab.$$eval('#tc-explorer tbody tr:first-child td',cells=>cells.map(cell=>{
                const {x,y,right}=cell.getBoundingClientRect();
                return [x,y,right];
            }));
            assert.equal(geometry.length,3);
            assert.ok(geometry.every(([,y,right],i)=>Math.abs(y-geometry[0][1])<2 && right<=width && (!i||geometry[i-1][2]<=geometry[i][0])),
                'Three selected fields should share one row at '+width+'px');
        }
    } finally {
        await tab.setViewport(viewport);
    }
    await visit(path+'&metrics=hq,price,world&q=iron&min-ilvl=1');
    await tab.click(choose);
    await submit('#tc-columns .tc-controls a');
    assert.deepEqual(await state(),['iLvl','Level','NQ','HQ','Vendor','Best world']);
    assert.equal(new URL(tab.url()).searchParams.get('min-ilvl'),'1');
    // Old comma/dot encodings, the GET chooser, and the results do not
    // require JavaScript. The native popover is rendered by the browser.
    await tab.setJavaScriptEnabled(false);
    try {
        await visit(path+'&hide-cols=vendor.hq,world');
        assert.deepEqual(await state(),['iLvl','Level','NQ']);
        await tab.click(choose);
        await tab.click(box('hq'));
        await submit(apply);
        assert.deepEqual(await state(),['iLvl','Level','NQ','HQ']);
    } finally {
        await tab.setJavaScriptEnabled(true);
    }
    // Demand proof. A sort/filter on a hidden field must see the whole
    // candidate set. Pinned periods stay fixed when the main window changes.
    const check=async()=>{
        const scope=path+'&q=Iron+Ingot';
        const getRule=()=>new URL(tab.url()).searchParams.get('gf');
        const marketFields='market-quality,market-sale-median-7,market-sales-per-day,market-alive';
        const cells=()=>tab.$$eval('#tc-explorer tbody tr:has([data-list-item="5057"]) [data-field]',items=>items.map(td=>td.textContent));
        await visit(scope+'&show-cols=market-sale-median-7.market-confidence&col-order=market-confidence.hq&col-widths=hq.153');
        const columns=await state();
        assert.deepEqual(columns.slice(0,2),['Confidence · 7d','HQ']);
        assert.ok(columns.includes('Median sale · 7d'));
        await visit(scope+'&metrics='+marketFields+'&research=1');
        assert.deepEqual(await state(),['Quality','Median sale · 7d','Sales/day','Listings']);
        const quoted=await cells();
        assert.ok(['NQ','HQ'].includes(quoted[0]));
        await tab.select('#tc-add-rule [name=field]','market-sale-median-7');
        await tab.type('#tc-add-rule [name=bound]','50k');
        await submit('#tc-add-rule button[type=submit]');
        await tab.waitForSelector('#tc-explorer .tc-rule-chips a');
        assert.match(await tab.$eval('#tc-explorer .tc-rule-chips',n=>n.innerText),/Median sale/);
        const page=new URL(tab.url()).searchParams;
        assert.equal(page.get('field'),'market-sale-median-7');
        await tab.$eval('#tc-filter-fold',d=>d.open=true);
        await submit('#tc-filter-fold button[type=submit]');
        assert.equal(JSON.parse(await getRule())['market-sale-median-7'].value,'50000,');
        await submit('#tc-explorer .tc-rule-chips a');
        assert.deepEqual(await cells(),quoted);
        assert.equal(await getRule(),null);
        await submit('#tc-explorer thead th:nth-child(3) a');
        assert.equal(new URL(tab.url()).searchParams.get('sort'),'market-sale-median-7');
        await tab.select('#tc-add-rule [name=window]','30');
        await submit('#tc-add-rule button[type=submit]');
        assert.equal((await cells())[1],quoted[1]);
        assert.equal(new URL(tab.url()).searchParams.get('window'),'30');
        const filter=JSON.stringify({item:{op:'eq',value:'Iron Ingot'},ilvl:{op:'range',value:'1,999'}});
        await visit(path+'&q=NotTheItem&gf='+encodeURIComponent(filter)+'&metrics=key,market-quality');
        assert.deepEqual(await state(),['Item ID','Quality']);
        assert.equal((await cells())[0],'5057');
        assert.equal(await tab.$$eval('#tc-explorer tbody tr',rows=>rows.length),1);
        await visit(scope+'&research=1');
        await submit('#tc-research a[href*="market-trend-7"]');
        assert.deepEqual((await state()).slice(-3),['Sales trend · 7d','Change · 7d','Listing floor · 30d']);
        assert.equal(await tab.$('#tc-add-rule [value=market-trend-7],#tc-filter-fold option[value=market-drift-7]'),null);
        const row = '#tc-explorer tbody tr:has([data-list-item="5057"])';
        const trace = row+' [data-field=market-trend-7] a';
        if (process.env.TEST_PRICING === '1' || await tab.$(trace)) {
            assert.ok(await tab.$(trace+' svg polyline'));
            const summary=await tab.$eval(trace,a=>a.getAttribute('aria-label'));
            assert.match(summary,/hourly sales over 7 days/);
            assert.ok(summary.includes(world));
            assert.match(await tab.$eval(row+' [data-field=market-drift-7] a',a=>a.textContent),/^[+-][\d.]+%$/);
            assert.equal(await tab.$eval(trace,a=>new URL(a.href).searchParams.get('period')),'7');
        }
    };
    await check();
    await visit(path+'&q=Iron+Ingot&research=1');
    await tab.click(choose);
    await tab.waitForSelector('#tc-col-find',{visible:true});
    await tab.type('#tc-col-find','Median sale');
    assert.equal(await tab.$$eval('#tc-columns .tc-col:not([hidden])',rows=>rows.length),5);
    await tab.click(box('market-sale-median-7'));
    await submit(apply);
    assert.ok((await state()).includes('Median sale · 7d'));
    await tab.setJavaScriptEnabled(false);
    try{await check();}finally{await tab.setJavaScriptEnabled(true);}
};
