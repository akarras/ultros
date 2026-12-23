const assert = require('node:assert/strict');
const followPage = require('./topcoat-follow.cjs');
const {showFilters} = require('./topcoat-phone-controls.cjs');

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
    const submit = selector => followPage(tab,selector,tab.isJavaScriptEnabled());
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
        await visit(base);
        await tab.click('#tc-column-filters summary');
        await tab.waitForFunction(()=>document.querySelector('#tc-add-rule button').textContent==='Apply filter');
        await tab.select('#tc-add-rule [name=field]','listing');
        await tab.select('#tc-add-rule [name=op]','lt');
        await tab.type('#tc-add-rule [name=bound]','2k');
        await submit('#tc-add-rule button');
        assert.deepEqual((await rules()).listing,{op:'lt',value:'2000'});
        const cheaper=await rows();
        assert.ok(cheaper.length && cheaper.every(r=>Number(r.fields[0])<2000));
        assert.match(await tab.$eval('.tc-rule-chips',n=>n.textContent),/<\s*2,?000/);
        await tab.click('#tc-column-filters summary');
        const ready=()=>tab.waitForFunction(()=>document.querySelector('#tc-add-rule button').textContent==='Apply filter');
        await ready();
        await tab.select('#tc-add-rule [name=field]','listing');
        const edited=()=>tab.$eval('#tc-add-rule',form=>['op','bound','upper'].map(k=>form.elements[k].value));
        assert.deepEqual(await edited(),['lt','2,000','']);
        await tab.select('#tc-add-rule [name=op]','range');
        await tab.type('#tc-add-rule [name=upper]','250');
        await submit('#tc-add-rule button[type=submit]');
        await tab.waitForSelector('#tc-column-filters[open] [role=alert]');
        await ready();
        assert.deepEqual(await edited(),['range','2,000','250']);
        assert.deepEqual((await rules()).listing,{op:'lt',value:'2000'},'A bad edit must leave the applied filter alone');
        await tab.focus('#tc-add-rule [name=upper]');
        await tab.keyboard.press('End');
        await tab.keyboard.type('0');
        await submit('#tc-add-rule button[type=submit]');
        assert.deepEqual((await rules()).listing,{op:'range',value:'2000,2500'});
        await visit('/vendor-sell/'+world+'?v=1&market-scope=region&sort=listing&category=48&metrics=quality,market-world');
        const source=await tab.$$eval('#tc-trades tbody tr',rows=>rows.map(row=>{
            const field=name=>row.querySelector('[data-field="'+name+'"]').textContent.trim();
            const item=row.querySelector('th').dataset.listItem;
            const quality=field('quality');
            const market=field('market-world');
            const path='/item/'+market+'/'+item+'?quality='+quality.toLowerCase();
            return {path,quality,market,links:[...row.querySelectorAll('a:not(.tc-filter-toggle)')].map(a=>a.getAttribute('href'))};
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
    // Travel is a mixed number/status column in Classic. Both the
    // importer and an explicit filter must preserve the status predicate.
    const sparse=process.env.TEST_SPARSE_WORLD;
    const recipe = '/recipe-analyzer/'+encodeURIComponent(sparse||world)+
        '?metrics=profit,travel,last_sale&buy=region&sell-scope=datacenter';
    await visit('/recipe-analyzer/'+world+'?v=1&cols=hop-gain'+query({'hop-gain':{op:'eq',value:'needed'}}));
    assert.deepEqual((await rules()).travel,{op:'eq',value:'needed'});
    const advanced=new URL(await tab.$eval('#tc-analysis .tc-title a[aria-label="Advanced table · Classic"]',a=>a.href));
    assert.deepEqual(JSON.parse(advanced.searchParams.get('gf'))['hop-gain'],{op:'eq',value:'needed'});
    await visit(recipe);
    const selectField=async field=>{
        if(!await tab.$eval('#tc-column-filters',d=>d.open)){
            if(tab.viewport().width<=720)await showFilters(tab);
            await tab.click('#tc-column-filters summary');
        }
        await tab.waitForFunction(()=>document.querySelector('#tc-add-rule option[value=dates]')?.textContent==='Date range (local)');
        await tab.select('#tc-add-rule [name=field]',field);
    };
    await selectField('travel');
    await tab.select('#tc-add-rule [name=op]','needed');
    assert(await tab.$eval('#tc-add-rule',form=>form.elements.bound.disabled && form.elements.upper.disabled));
    await submit('#tc-add-rule button');
    assert.deepEqual((await rules()).travel,{op:'eq',value:'needed'});
    const travel=await tab.$$eval('#tc-trades td[data-field="travel"]',cells=>cells.map(c=>c.textContent.trim()));
    if(sparse)assert.ok(travel.length,'A sparse home market should require buying away from home');
    assert.ok(travel.every(value=>value==='Needed'));
    // The browser interprets absolute dates locally, including a different
    // daylight-saving offset on either side of a season change.
    const viewport=tab.viewport();
    await tab.emulateTimezone('America/Denver');
    try {
        await tab.setViewport({width:320,height:844,isMobile:true,hasTouch:true});
        await visit(recipe);
        await selectField('last_sale');
        await tab.select('#tc-add-rule [name=op]','dates');
        await tab.addScriptTag({path:require.resolve('axe-core/axe.min.js')});
        const issues=await tab.evaluate(async ()=>(await window.axe.run({include:[['#tc-column-filters']]},{
            runOnly:{type:'tag',values:['wcag2a','wcag2aa','wcag21a','wcag21aa','wcag22aa']}
        })).violations.map(v=>[v.id,v.nodes[0].target,v.nodes[0].failureSummary]));
        assert.deepEqual(issues,[]);
        await tab.$eval('#tc-add-rule',form=>{
            const {bound,upper}=form.elements;
            if(bound.type!=='datetime-local' || upper.type!=='datetime-local')throw Error('Missing calendar input');
            if([form,bound,upper].some(n=>n.scrollWidth>n.clientWidth+1))throw Error('Calendar overflow');
            bound.value='2025-03-09T02:15';
            bound.dispatchEvent(new Event('input'));
            if(bound.checkValidity())throw Error('Accepted skipped local time');
            for(const [n,value] of [[bound,'2025-03-09T01:30'],[upper,'2025-03-09T03:30']]){
                n.value=value;
                n.dispatchEvent(new Event('input'));
            }
        });
        await submit('#tc-add-rule button');
        const seconds=s=>Date.parse(s)/1000;
        const range=seconds('2025-03-09T08:30Z')+','+seconds('2025-03-09T09:30Z');
        assert.deepEqual((await rules()).last_sale,{op:'range',value:range});
        assert.match(await tab.$eval('.tc-rule-chips',n=>n.textContent),/08:30 UTC.*09:30 UTC/);
        await selectField('last_sale');
        const values=()=>tab.$eval('#tc-add-rule',form=>['op','bound','upper'].map(k=>form.elements[k].value));
        assert.deepEqual(await values(),['dates','2025-03-09T01:30','2025-03-09T03:30']);
        await tab.select('#tc-add-rule [name=op]','range');
        assert.deepEqual(await values(),['range','','']);
        const presets='#tc-add-rule .tc-within button';
        assert.deepEqual(await tab.$$eval(presets,nodes=>nodes.map(n=>n.textContent)),['24h','3d','7d','30d']);
        await tab.tap(presets+':nth-of-type(3)');
        assert.deepEqual(await values(),['range','7d','']);
        await submit('#tc-add-rule button[type=submit]');
        assert.deepEqual((await rules()).last_sale,{op:'range',value:'-7d,'});
        await selectField('last_sale');
        assert.deepEqual(await values(),['range','7d','']);
        await tab.select('#tc-add-rule [name=field]','travel');
        assert.deepEqual(await values(),['range','','']);
        await tab.setViewport(viewport);
        // Denver's second 01:30 is one hour after the instant picked by
        // new Date('2025-11-02T01:30'). An unchanged endpoint must survive.
        const fallStart=seconds('2025-11-02T08:30Z');
        await visit(recipe+query({last_sale:{op:'range',value:fallStart+','}}));
        await selectField('last_sale');
        assert.deepEqual(await values(),['dates','2025-11-02T01:30','']);
        await tab.$eval('#tc-add-rule [name=upper]',n=>n.value='2025-11-02T03:30');
        await submit('#tc-add-rule button[type=submit]');
        assert.deepEqual((await rules()).last_sale,{op:'range',value:fallStart+','+seconds('2025-11-02T10:30Z')});
        await tab.setJavaScriptEnabled(false);
        await visit(recipe);
        assert.deepEqual(await values(),['contains','',''],'Item names use Contains before the editor loads');
        if(!await tab.$eval('#tc-column-filters',d=>d.open))await tab.click('#tc-column-filters summary');
        await tab.select('#tc-add-rule [name=field]','last_sale');
        await tab.select('#tc-add-rule [name=op]','dates');
        await tab.type('#tc-add-rule [name=bound]','2025-03-09T08:30');
        await tab.type('#tc-add-rule [name=upper]','2025-03-09T09:30');
        await submit('#tc-add-rule button');
        assert.deepEqual((await rules()).last_sale,{op:'range',value:range});
    }finally{
        await tab.setJavaScriptEnabled(true);
        await tab.setViewport(viewport);
        await tab.emulateTimezone('');
    }
    console.log('Recipe travel states, Classic links, local calendar and no-script UTC filters passed');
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
        const advanced=new URL(await tab.$eval('#tc-analysis .tc-title a[aria-label="Advanced table · Classic"]',a=>a.href));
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
