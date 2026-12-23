'use strict';
const assert = require('node:assert/strict');
const {showTable,hideTable} = require('./topcoat-phone-controls.cjs');

// The test market has a sell world and two cheaper buy worlds. Verify the
// complete count and rank, including ties, before testing the controls.
async function compareTrades(tab, base, world) {
    let matched=0;
    const origin=new URL(base);
    for (const filters of [
        'sort=profit&dir=desc&profit=1',
        'sort=profit-per-day&dir=desc&profit=1&ppd=500&world=Cactuar&tax=false&revenue=sale-median&window=30',
        'sort=buy-price&dir=asc&min-buy=100&quality=nq',
    ]) {
        const path = '/flip-finder/'+world+'?v=1&show-suspicious=true&cols=profit_per_day,roi,sale_estimate,world&'+filters;
        if (process.env.TEST_RANKINGS==='1') {
            matched+=await require('./topcoat-rankings.cjs')(tab,new URL(path,origin));
            continue;
        }
        await tab.goto(new URL(path+'&full=1',origin).href,{waitUntil:'domcontentloaded',timeout:90000});
        await tab.waitForFunction(()=>window.finishedHydration,{timeout:120000});
        await tab.waitForSelector('[role=row][aria-rowindex="2"]',{timeout:30000});
        // Wait for the 7-day turnover estimate and selected statistic to
        // settle. Hydration can finish while the sale windows are in flight.
        await tab.waitForFunction(() =>
            document.querySelector('[role=grid] [role=row][aria-rowindex="2"]') &&
            ![...document.querySelectorAll('p[role=status]')].some(p=>p.textContent.includes('Loading sale prices')),
        {timeout:45000});
        const classic=await tab.evaluate(()=>{
            const grid=document.querySelector('[role=grid]');
            return {count:Number(grid.getAttribute('aria-rowcount'))-1,
                rows:[...grid.querySelectorAll('[role=row][aria-rowindex]:not([aria-rowindex="1"])')].map(r=>{
                    const values=[...r.querySelectorAll('[role=gridcell],[role=cell]')].map(c=>c.innerText.trim().split('\n')[0]);
                    const [quality,item,...fields]=values;
                    return [item, quality || 'NQ',...fields];
                })};
        });
        await require('./topcoat-density.cjs').denseResults(tab,new URL(path,origin));
        const current=await tab.evaluate(()=>{
            const doc=document;
            return {count:parseInt(doc.querySelector('#tc-results h2')?.textContent.replaceAll(',','')),
                rows:[...doc.querySelectorAll('#tc-trades tbody tr')].map(r=>[
                    r.querySelector('th span').firstChild.textContent.trim(),
                    ...['quality','profit','profit_per_day','roi','cost','price','source'].map(key=>
                        r.querySelector('[data-field="'+key+'"]').textContent.trim())
                ])};
        });
        assert.equal(current.count,classic.count,filters+' total');
        assert.ok(classic.rows.length && current.rows.length,'TEST_PRICING needs priced trades');
        for (const [i,row] of classic.rows.entries()) {
            if (i>=current.rows.length) break;
            assert.deepEqual(current.rows[i],row,filters+' #'+(i+1)+' '+JSON.stringify({beta:current.rows[i],classic:row}));
            matched++;
        }
    }
    console.log('Matched classic pricing and rank for',matched,'trades');
}

async function exerciseStrategy(tab, visit, world) {
    const go = selector => require('./topcoat-follow.cjs')(tab,selector);
    const nav='.tc-flip-modes a';
    await visit('/flip-finder/'+world+'?vel=0.25&sold=Week&sales=2');
    await go(nav+':last-child');
    assert.equal(new URL(tab.url()).searchParams.get('scan'),'all');
    assert.equal(await tab.$eval('#tc-analysis [name=rank]',el=>el.value),'profit_per_day');
    assert.equal(await tab.$eval('#tc-model [name=last-sold]',el=>el.value),'7d');
    if (!await tab.$eval('#tc-model summary',el=>el.getClientRects().length)) await tab.click('#tc-filter-fold summary');
    if (!await tab.$eval('#tc-model',el=>el.open)) await tab.click('#tc-model summary');
    await tab.select('#tc-model [name=tax]','0');
    await tab.select('#tc-model [name=revenue]','sale-median');
    await tab.select('#tc-model [name=window]','30');
    await tab.type('#tc-model [name=next]','7d');
    if (process.env.TEST_PRICING==='1') await tab.select('#tc-model [name=source]','Cactuar');
    await go('#tc-model button');
    const params=new URL(tab.url()).searchParams;
    for(const [k,v] of Object.entries({sales:'2',vel:'0.25','last-sold':'7d',next:'7d',tax:'0',revenue:'sale-median',window:'30'})) {
        assert.equal(params.get(k),v,k);
    }
    const advanced = new URL(await tab.$eval('#tc-analysis .tc-title a',a=>a.href));
    assert.equal(advanced.pathname,'/flip-finder/'+world);
    assert.equal(advanced.searchParams.get('tax'),'false');
    assert.equal(advanced.searchParams.get('last-sold'),'7d');
    assert.equal(advanced.searchParams.get('next-sale'),'7d');
    if (process.env.TEST_PRICING==='1') {
        assert.equal(advanced.searchParams.get('world'),'Cactuar');
        const rows=await tab.$$eval('#tc-trades tbody tr',list=>list.map(r=>{
            const number=key=>Number(r.querySelector('[data-field="'+key+'"]').textContent.replaceAll(',','').replace('−','-'));
            return [r.querySelector('th small').textContent.includes('Cactuar'), number('profit'),number('cost'),number('price'), r.querySelector('td:last-child a').href];
        }));
        assert.ok(rows.length);
        for (const [cactuar,profit,buy,sell,link] of rows) {
            assert.ok(cactuar);
            assert.equal(profit,sell-buy);
            assert.equal(new URL(link).searchParams.get('compare-buy-from'),'Cactuar');
        }
        const csv=await tab.$eval('.tc-export-all',a=>a.href);
        const response=await fetch(csv,{headers:{cookie:'TOPCOAT=1'}});
        assert.equal(response.status,200);
        const count=await tab.$eval('#tc-results h2',h=>parseInt(h.textContent.replaceAll(',','')));
        assert.equal((await response.text()).trim().split('\r\n').length,count+1);
        assert.ok(await tab.$$eval('#tc-trades tbody tr',list=>list.every(row=>{
            const item=new URL(row.querySelector('th a').href);
            const trade=new URL(row.querySelector('td:last-child a').href);
            return item.searchParams.get('quality')===trade.searchParams.get('quality')
                && item.pathname===trade.pathname;
        })),'Opening an item should keep the quality of the trade');
        const viewport=tab.viewport();
        try {
            await tab.setViewport({...viewport,width:320});
            await tab.waitForSelector('#tc-trades .tc-inspect-open');
            const dense = '#tc-dense';
            await tab.waitForSelector(dense+'[data-ready]');
            // The wide table scrolls in its own viewport. Hidden button
            // labels must not make the full document wider than the phone.
            const fits = () => tab.evaluate(() =>
                document.documentElement.scrollWidth<=document.documentElement.clientWidth+1);
            assert.ok(await fits(),'Phone action buttons must fit the viewport');
            await showTable(tab);
            assert.ok(await fits(),'The table options must fit the viewport');
            await tab.click(dense);
            try {
                assert.ok(await fits(),'Actions must also fit after toggling Dense');
            } finally {
                await tab.click(dense);
            }
            await hideTable(tab);
        } finally {
            await tab.setViewport(viewport);
        }
    }
    const reset=new URL(await tab.$eval('#tc-filter-fold form > a',a=>a.href));
    assert.equal(reset.searchParams.get('scan'),'all','Reset must keep the chosen scan');
    await go(nav+':first-child');
    assert.equal(await tab.$('#tc-model [name=next]'),null);
    const quick=new URL(tab.url()).searchParams;
    for(const [key,value] of Object.entries({sales:'2',vel:'0.25',sold:'Week',page:'1'})){
        assert.equal(quick.get(key),value,key);
    }
    for(const key of ['source','tax','next','scan','revenue','last-sold'])assert.ok(!quick.has(key),key);
    await go('#tc-analysis [data-limit=vel]');
    assert.equal(new URL(tab.url()).searchParams.has('vel'),false);
    assert.equal(new URL(tab.url()).searchParams.get('sales'),'2');
    assert.equal(await tab.$eval('#tc-limits [name=sold]',n=>n.value),'Week');
}
module.exports={compareTrades,exerciseStrategy};
