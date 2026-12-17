const assert=require('node:assert/strict');

module.exports=async function explorer(tab,visit,world) {
    const path='/items?world='+encodeURIComponent(world);
    const state=()=>tab.$$eval('#tc-explorer tbody tr:first-child td',cells=>cells.map(c=>c.dataset.column));
    const submit=async (selector,inPlace=false)=>{
        if(inPlace)await tab.waitForSelector('#tc-page[data-navigate=explorer]');
        const [response]=await Promise.all([tab.waitForNavigation({waitUntil:'domcontentloaded'}),tab.click(selector)]);
        if(inPlace)assert.equal(response,null,selector+' should update Explorer without replacing the document');
    };
    const choose='#tc-explorer .tc-pick';
    const apply='#tc-columns button[type=submit]';
    const box=id=>'#tc-columns [name=metrics][value="'+id+'"]';
    const metal='button[formaction="/items/category/48"]';
    const openMetals=async()=>{
        const summary='.tc-catalog-links details:has('+metal+') summary';
        await tab.focus(summary);
        await tab.keyboard.press('Enter');
        await tab.waitForSelector(metal,{visible:true});
    };
    // Global search can include multiple destinations with the same name.
    // A name comparison should lead to the filterable market table.
    await visit('/items?search=Iron+Ingot');
    const hits='#tc-search-results li';
    assert.equal(await tab.$eval(hits+' a[href="/item/5057"] span',n=>n.textContent),'Market');
    assert.equal(await tab.$eval(hits+' a[href^="/recipe/"] span',n=>n.textContent),'Recipe');
    await submit('#tc-search-results nav a[href*="q=Iron"]');
    assert.equal(await tab.$eval('.tc-filters [name=q]',n=>n.value),'Iron Ingot');
    assert.equal(new URL(tab.url()).searchParams.has('search'),false);

    const quotes='#tc-explorer tbody tr:has([data-list-item="5057"])';
    const quoteLink=column=>quotes+' [data-column="'+column+'"] a.tc-gil';
    await visit(path+'&q=Iron+Ingot&min-ilvl=1&metrics=price,hq,vendor&sort=name&dir=asc&page=3');
    await openMetals();
    await submit(metal,true);
    assert.equal(new URL(tab.url()).pathname,'/items/category/48');
    assert.equal(await tab.$eval(metal,n=>n.getAttribute('aria-current')),'page');
    assert.equal(await tab.$eval(quoteLink('Vendor'),a=>a.getAttribute('href')),'/item/'+world+'/5057?view=sources#tc-vendors');
    if(process.env.TEST_PRICING==='1'){
        for(const quality of ['NQ','HQ']){
            assert.equal(await tab.$eval(quoteLink(quality),a=>a.getAttribute('href')),
                '/item/'+world+'/5057?quality='+quality.toLowerCase()+'#listings');
        }
        const amounts=await tab.$$eval(quotes+' td a.tc-gil',links=>links.map(a=>[
            Number(a.textContent.replace(/,/g,'')),a.classList.contains('tc-price'),
            a.getAttribute('aria-label').includes('Lowest shown unit price')]));
        const lowest=Math.min(...amounts.map(row=>row[0]));
        assert.ok(amounts.every(([price,marked,announced])=>marked===(price===lowest)&&announced===marked));
    }
    await submit('#tc-explorer .tc-rule-chips a[aria-label="Remove iLvl ≥ 1"]',true);
    const scoped=new URL(tab.url());
    assert.equal(scoped.pathname,'/items/category/48');
    assert.equal(scoped.searchParams.get('min-ilvl'),null);
    assert.deepEqual(['world','q','metrics','sort','dir','page'].map(key=>scoped.searchParams.get(key)),
        [world,'Iron Ingot','price,hq,vendor','name','asc','1']);
    await submit('#tc-explorer .tc-title small a',true);
    assert.equal(new URL(tab.url()).pathname,'/items');
    assert.deepEqual(await state(),['NQ','HQ','Vendor']);
    assert.equal(await tab.$eval('.tc-filters [name=world]',n=>n.value),world);
    await visit(path+'&q=Iron+Ingot&min-ilvl=80&max-ilvl=1');
    await submit('#tc-explorer [role=alert] a',true);
    assert.ok(await tab.$(quotes));
    assert.equal(new URL(tab.url()).searchParams.get('min-ilvl'),'1');
    await visit(path+'&cols=hq,vendor&q=iron');
    assert.deepEqual(await state(),['NQ','HQ','Vendor']);
    await tab.click(choose);
    const move='[aria-label="Move HQ up"]';
    await tab.waitForSelector(move,{visible:true});
    await tab.focus(move);
    await tab.keyboard.press('Enter');
    await tab.click(box('vendor'));
    await tab.click(box('world'));
    await submit(apply,true);
    assert.ok(await tab.$(choose+':focus'));
    assert.deepEqual(await state(),['HQ','NQ','Best world']);
    let params=new URL(tab.url()).searchParams;
    assert.equal(params.get('q'),'iron');
    assert.equal(params.has('cols'),false);
    assert.deepEqual(params.getAll('metrics'),['hq','price','world']);
    await submit('#tc-explorer thead th:nth-child(2) a',true);
    assert.ok(await tab.$('#tc-table-page [aria-sort=ascending] a:focus'));
    assert.deepEqual(await state(),['HQ','NQ','Best world']);
    params=new URL(tab.url()).searchParams;
    assert.equal(params.get('sort'),'hq');
    assert.equal(params.get('metrics'),'hq,price,world');
    await tab.$eval('#tc-filter-fold',fold=>fold.open=true);
    await tab.type('.tc-filters [name=min-ilvl]','1');
    await submit('.tc-filters button[type=submit]',true);
    assert.deepEqual(await state(),['HQ','NQ','Best world']);
    // Page, sort and go Back without remounting the sidebar, picker, or
    // the saved view context. New rows must receive exactly one add button.
    const views='#tc-explorer .tc-title button[aria-haspopup=dialog]';
    const mounted=await tab.evaluateHandle(views=>['#tc-site-nav','#tc-filter-fold',views].map(s=>document.querySelector(s)),views);
    await submit('.tc-grid-pager [rel=next]',true);
    assert.equal(new URL(tab.url()).searchParams.get('page'),'2');
    assert.ok(await tab.$('#tc-table-page:focus'));
    const firstRow='#tc-table-page tbody tr:first-child th';
    const pageTwo=await tab.$eval(firstRow,th=>th.dataset.listItem);
    await submit('#tc-table-page thead [aria-sort=ascending] a',true);
    await tab.goBack();
    await tab.waitForFunction((selector,item)=>document.querySelector(selector)?.dataset.listItem===item &&
        document.querySelector('.tc-grid-pager [name=page]')?.value==='2',{},firstRow,pageTwo);
    assert.ok(await mounted.evaluate(nodes=>nodes.every(n=>n.isConnected)));
    await mounted.dispose();
    assert.equal((await tab.$$(views)).length,1);
    assert.ok(await tab.$$eval('#tc-table-page tbody th',cells=>cells.every(th=>th.querySelectorAll('.tc-list-pick').length===1)));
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
            await tab.click('#tc-filter-fold summary');
            await tab.type('.tc-filters [name=min-ilvl]','1');
            await submit('.tc-filters button[type=submit]',true);
            assert.ok(await tab.$('#tc-filter-fold:not([open]) > summary:focus'));
            assert.ok(await tab.$('.tc-rule-chips [aria-label="Remove iLvl ≥ 1"]'));
            await submit('#tc-explorer .tc-title a.tc-view-button',true);
            assert.ok(await tab.$('#tc-research[open] > summary:focus'));
            await tab.waitForSelector('#tc-add-rule[data-ready]');
            await submit('#tc-research a[href*="market-trend-7"]',true);
            assert.ok(await tab.$('#tc-table-page:focus'));
            await openMetals();
            assert.ok(await tab.$eval(metal,n=>n.getBoundingClientRect().height>=44 && n.getBoundingClientRect().right<=innerWidth));
            await visit('/items?search=Iron+Ingot');
            assert.ok(await tab.$$eval(hits+' a',entries=>entries.every(n=>n.getBoundingClientRect().height>=44 &&
                n.scrollWidth<=n.clientWidth+1)),'Search destinations fit at '+width+'px');
        }
    } finally {
        await tab.setViewport(viewport);
    }
    await visit(path+'&metrics=hq,price,world&q=iron&min-ilvl=1');
    await tab.click(choose);
    await submit('#tc-columns .tc-controls a',true);
    assert.deepEqual(await state(),['iLvl','Level','NQ','HQ','Vendor','Best world']);
    assert.equal(new URL(tab.url()).searchParams.get('min-ilvl'),'1');
    await tab.type('.tc-filters [name=q]','-unlikely-xyzzy');
    await submit('.tc-filters button[type=submit]',true);
    assert.ok(await tab.$('.tc-deferred .tc-note[role=status]:focus'));
    await tab.keyboard.press('Tab');
    assert.ok(await tab.$('.tc-deferred .tc-note a:focus'));
    await submit('.tc-deferred .tc-note a:focus',true);
    assert.ok(await tab.$('#tc-table-page:focus'));
    // Old comma/dot encodings, the GET chooser, and the results do not
    // require JavaScript. The native popover is rendered by the browser.
    await tab.setJavaScriptEnabled(false);
    try {
        await visit(path+'&q=unlikely-xyzzy&metrics=price,vendor');
        await submit('#tc-explorer .tc-note[role=status] a');
        assert.equal(new URL(tab.url()).searchParams.get('world'),world);
        assert.deepEqual(await state(),['NQ','Vendor']);
        await openMetals();
        await submit(metal);
        assert.equal(new URL(tab.url()).pathname,'/items/category/48');
        assert.deepEqual(await state(),['NQ','Vendor']);
        await submit('.tc-filter-range a:not([href*="full="])');
        assert.equal(new URL(tab.url()).searchParams.get('world'),world);
        assert.equal(new URL(tab.url()).searchParams.get('page'),'1');
        const job='a[href^="/items/jobset/SAM?"]';
        await tab.click('.tc-catalog-links details:has('+job+') summary');
        await submit('.tc-catalog-links '+job);
        assert.equal(new URL(tab.url()).searchParams.get('world'),world);
        await submit('#tc-page .tc-title a[href^="/items?world="]');
        assert.equal(await tab.$eval('#tc-explorer select[name=world]',node=>node.value),world);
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
        await submit('#tc-explorer .tc-rule-chips a');
        const last=new URL(await tab.$eval('#tc-explorer .tc-rule-chips a',a=>a.href)).searchParams;
        assert.deepEqual(['gf','page','world','metrics'].map(key=>last.get(key)),[null,'1',world,'key,market-quality']);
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
