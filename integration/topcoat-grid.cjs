const assert = require('node:assert/strict');

// Exercise projection and hidden predicates against complete local rankings.
// Native forms and links should produce identical URLs with scripting off.
module.exports = async function grid(tab, visit, world) {
    const base = '/vendor-sell/' + world + '?profit=-50000000&metrics=listing,tax,quality&rank=listing&dir=asc';
    const query = filters => '&gf=' + encodeURIComponent(JSON.stringify(filters));
    for(const value of ['PurpleGatherers', "Purple Gatherers' Scrip", 'Purple gatherers']){
        await visit('/scrip-sources/'+world+'?v=1&metrics=currency&sort=amount'+
            query({'scrip-type':{op:'eq',value}}));
        const labels=await tab.$$eval('#tc-trades td[data-field=currency]',cells=>cells.map(c=>c.textContent));
        assert.ok(labels.length>0 && labels.every(label=>label==='Purple gatherers'),value);
    }
    const submit = selector => Promise.all([
        tab.waitForNavigation({waitUntil:'domcontentloaded'}), tab.click(selector),
    ]);
    const rows = () => tab.$$eval('#tc-trades tbody tr', list => list.map(tr => ({
        id: tr.querySelector('th').dataset.listItem,
        fields: [...tr.querySelectorAll('td[data-column]')].map(td => td.textContent.trim().replaceAll(',', '')),
    })));
    const rules = () => tab.$eval('#tc-analysis [name=gf]', input => JSON.parse(input.value));
    const check = async scripted => {
        await visit(base);
        assert.ok(await tab.$('#tc-column-filters'), 'filter editor');
        const first = await rows();
        if (!first.length) {
            assert.notEqual(process.env.TEST_PRICING, '1', 'a populated board is required');
            return;
        }
        const prices = first.map(row => Number(row.fields[0]));
        assert.deepEqual(prices,[...prices].sort((a,b)=>a-b));
        await tab.click('#tc-column-filters summary');
        if (scripted) await tab.waitForFunction(()=>document.querySelector('#tc-add-rule button').textContent === 'Apply filter');
        await tab.select('#tc-add-rule [name=field]', 'listing');
        await tab.select('#tc-add-rule [name=op]', 'range');
        await tab.type('#tc-add-rule [name=bound]', '2k');
        await submit('#tc-add-rule button');
        assert.equal((await rules()).listing.value, '2000,');
        const over = await rows();
        assert.ok(over.every(r=>Number(r.fields[0])>=2000));
        if (process.env.TEST_PRICING === '1') {
            assert.equal(over.length, 40);
            assert.ok(prices.every(price => price < 2000), 'test the case where filtering one page would find nothing');
        }
        await tab.click('#tc-column-filters summary');
        if (scripted) await tab.waitForFunction(()=>document.querySelector('#tc-add-rule button').textContent === 'Apply filter');
        await tab.select('#tc-add-rule [name=field]', 'quality');
        await tab.select('#tc-add-rule [name=op]', 'eq');
        await tab.type('#tc-add-rule [name=bound]', 'NQ');
        await submit('#tc-add-rule button');
        assert.deepEqual(Object.keys(await rules()), ['listing','quality']);
        assert.ok((await rows()).every(r=>r.fields[2]==='NQ' && Number(r.fields[0])>=2000));
        if (await tab.$('#tc-trades')) {
            await submit('#tc-trades [data-rank-label="Tax"] a');
            assert.equal(new URL(tab.url()).searchParams.get('rank'),'tax');
            assert.equal(Object.keys(await rules()).length,2);
            await submit('#tc-trades thead th:first-child a');
            assert.equal(new URL(tab.url()).searchParams.get('rank'),'item');
            const count = await tab.$eval('#tc-results h2',n=>Number(n.textContent.split(' ')[0].replaceAll(',','')));
            const csv = await tab.$eval('.tc-export-all', async link=> {
                const res=await fetch(link.href);
                return [res.status, (await res.text()).trimEnd().split('\r\n')];
            });
            assert.equal(csv[0],200);
            assert.equal(csv[1].length, count+1, 'export filter count');
            for(const line of csv[1].slice(1)) assert.match(line,/,NQ,\d+,\d+,NQ,/);
            if (count>40) {
                const before = await rows();
                await submit('#tc-results .tc-pager a:last-child');
                assert.equal(new URL(tab.url()).searchParams.get('page'),'2');
                assert.equal(Object.keys(await rules()).length,2);
                assert.ok((await rows()).every(r=>!before.some(row=>row.id===r.id)));
            }
        }
        await submit('#tc-analysis .tc-rule-chips a:last-child');
        assert.equal(await tab.$('#tc-analysis [name=gf]'), null);
        await visit(base+'&field=tax&op=range&bound=5&upper=1');
        assert.match(await tab.$eval('#tc-column-filters [role=alert]',n=>n.innerText),/lower bound/);
        const hidden = query({listing:{op:'range',value:'2000,'},quality:{op:'eq',value:'NQ'}});
        await visit(base.replace('listing,tax,quality','profit')+hidden);
        const filtered = await rows();
        if(process.env.TEST_PRICING==='1') assert.equal(filtered.length,40);
        assert.ok(filtered.every(r=>r.fields.length===1));
        await visit(base+hidden);
        assert.deepEqual(filtered.map(r=>r.id),(await rows()).map(r=>r.id));
    };
    await check(true);
    await tab.setJavaScriptEnabled(false);
    try { await check(false); } finally { await tab.setJavaScriptEnabled(true); }
    if(process.env.TEST_PRICING==='1'){
        await visit('/vendor-sell/'+world+'?v=1&market-scope=region&sort=listing&category=48&metrics=quality,market-world');
        const source=await tab.$$eval('#tc-trades tbody tr',rows=>rows.map(row=>{
            const field=name=>row.querySelector('[data-field="'+name+'"]').textContent.trim();
            const item=row.querySelector('th').dataset.listItem;
            const quality=field('quality');
            const market=field('market-world');
            const path='/item/'+market+'/'+item+'?quality='+quality.toLowerCase();
            return {path,quality,market,links:[...row.querySelectorAll('a')].map(a=>a.getAttribute('href'))};
        }));
        assert.ok(source.length,'Seed a regional metal market');
        for(const {links,path} of source)assert.deepEqual(links,[path,path]);
        const csv=await tab.$eval('.tc-export-all',async a=>(await (await fetch(a.href)).text()).trimEnd().split('\r\n'));
        assert.equal(csv[0],'Item,Context,Quality,Listing world,Details,Market URL');
        for(const [index,{quality,market,path}] of source.entries()){
            assert.ok(csv[index+1].includes(','+quality+','+quality+','+market+','));
            assert.ok(csv[index+1].endsWith(path),'Export must open the same listing as the table');
        }
    }
    await visit('/recipe-analyzer/'+world+'?metrics=profit,job&rank=job'+query({job:{op:'eq',value:'BSM'}}));
    const jobs = await rows();
    if(process.env.TEST_PRICING==='1') assert.ok(jobs.length);
    assert.ok(jobs.every(r=>r.fields[1]==='BSM'));
    await visit('/trends/'+world+'?metrics=quality,pct_change&rank=quality'+query({quality:{op:'eq',value:'NQ'}}));
    assert.ok((await rows()).every(r=>r.fields[0]==='NQ'));
    assert.equal(await tab.$('#tc-trades .tc-trace'),null,'Unselected hourly prices should be omitted');
    // The 24-hour trend is a display column, separate from the price difference.
    // A classic column layout must not force a switch back to the WASM client.
    const trends='/trends/'+world;
    const openTrends=async query=>{
        await visit(trends+query);
        assert.ok(await tab.$('#tc-analysis'),'Expected server table for '+query);
    };
    await openTrends('?v=1&cols=trend,vwap');
    if(await tab.$('#tc-trades')){
        const headings=await tab.$$eval('#tc-trades thead th',cells=>cells.map(c=>c.textContent.trim()));
        assert.deepEqual(headings,['Item','24h price','VWAP','Details']);
        assert.equal(await tab.$('#tc-trades thead th:nth-child(2) a'),null);
        assert.equal(await tab.$('#tc-add-rule [name=field] option[value=trend]'),null);
        const advanced=new URL(await tab.$eval('#tc-analysis .tc-title a[aria-label="Advanced table"]',a=>a.href));
        assert.equal(advanced.searchParams.get('cols'),'trend,vwap');
        const first=await tab.$('#tc-trades td[data-field=trend] .tc-trace');
        if(first){
            const label=await first.evaluate(svg=>svg.getAttribute('aria-label'));
            const csv=await tab.$eval('#tc-trades',async table=>{
                const {pageCsv}=await import('/static/workspace-analysis.js');
                return pageCsv(table);
            });
            assert.ok(csv.includes(label),'Page CSV should include the visible hourly summary');
        }
        const all=await tab.$eval('.tc-export-all',a=>a.href);
        const response=await fetch(all,{headers:{cookie:'TOPCOAT=1'}});
        assert.equal(response.status,200);
        assert.equal((await response.text()).split('\r\n')[0],'Item,Context,VWAP,Details,Market URL');
    } else {
        assert.notEqual(process.env.TEST_PRICING,'1','Need populated trends for layout verification');
    }
    await openTrends('?hide-cols=trend');
    assert.equal(await tab.$('#tc-trades .tc-trace'),null);
    if(await tab.$('#tc-trades'))assert.ok(await tab.$('#tc-trades td[data-field=pct_change]'));
    await visit('/flip-finder/'+world+'?metrics=quality,source&rank=source'+query({quality:{op:'eq',value:'NQ'}}));
    assert.ok((await rows()).every(r=>r.fields[0]==='NQ'));
};
