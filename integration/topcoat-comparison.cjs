'use strict';
const assert=require('node:assert/strict');

// The busy and quiet markets can pick different interval widths separately.
// Compare only like markets with a single common interval and quality filter.
module.exports=async function comparison(tab,visit,world,scripting){
    const peer=world==='Faerie'?'Gilgamesh':'Faerie';
    const path='/item/'+world+'/5057';
    const pricing=process.env.TEST_PRICING==='1';
    const ready='.tc-study'+(scripting?'[data-active]':'');
    const state=()=>new URL(tab.url()).searchParams;
    const center=selector=>tab.$eval(selector,n=>n.scrollIntoView({block:'center',behavior:'instant'}));
    const reveal=async selector=>{
        if(await tab.$eval(selector,n=>n.closest('.tc-study-plan:not([open])')?.querySelector('summary').checkVisibility())){
            await center('.tc-study-plan summary');
            await tab.click('.tc-study-plan summary');
            assert.ok(await tab.$eval('.tc-study-plan',n=>n.open));
        }
        await center(selector);
    };
    const click=async(selector,fragment=true)=>{
        await reveal(selector);
        if(!scripting || !fragment){
            await Promise.all([tab.waitForNavigation({waitUntil:'domcontentloaded'}),tab.click(selector)]);
        } else {
            const panel=await tab.$(ready);
            const [response]=await Promise.all([
                tab.waitForResponse(r=>r.request().headers()['x-ultros-market']==='chart'),
                tab.click(selector)
            ]);
            assert.equal(response.status(),200);
            await tab.waitForFunction(old=>!old.isConnected,{},panel);
        }
        await tab.waitForSelector(ready);
    };
    await visit(path+'?against='+peer+'&period=7&quality=nq');
    await click('.tc-chart-more',false);
    assert.equal(await tab.$eval('#tc-peer',n=>n.value),peer);
    assert.equal(state().get('range'),'7d');
    assert.match(await tab.$eval('.tc-study-head span',n=>n.textContent),/NQ/);
    const names=()=>tab.$$eval('.tc-series-control',nodes=>nodes.map(n=>n.textContent));
    const gap=()=>tab.$eval('.tc-gap',n=>n.textContent);
    if(pricing){
        assert.ok((await names()).some(n=>n.includes(peer)));
        assert.ok((await names()).some(n=>n.includes(world)));
        assert.match(await gap(),/Shared weighted average .*UTC/);
        const note=await tab.$eval('.tc-gap strong',n=>n.textContent);
        assert.equal(await tab.$eval('.tc-plan-summary b',n=>n.textContent),note);
        if(await tab.$eval('.tc-study-plan summary',n=>n.checkVisibility())){
            assert.equal(await tab.$eval('.tc-study-plan',n=>n.open),false);
            // Leave room for the plot even with the fixed phone navigation.
            await tab.$eval('#market-history',n=>n.scrollIntoView({block:'start',behavior:'instant'}));
            assert.ok(await tab.$eval('.tc-study .tc-scene',n=>n.getBoundingClientRect().top+100<innerHeight));
        }
        const floor=await tab.$('.tc-floor-key');
        if(floor)assert.ok((await floor.evaluate(n=>n.textContent)).includes(world));
        await click('[data-study="candles"]');
        assert.match(await gap(),/Shared close/);
        await click('[data-study="range"]');
        assert.match(await gap(),/Shared median/);
        await click('[data-study="isolate"]');
        assert.match(await gap(),/Show both/);
        await click('[data-study="show-pair"]');
        assert.match(await gap(),/Shared median/);
    }
    assert.ok(await tab.evaluate(()=>document.documentElement.scrollWidth<=innerWidth+1));
    await click('[data-study="density"]');
    assert.equal(await tab.$('#tc-peer'),null);
    assert.ok((await tab.$eval('.tc-study-message',n=>n.textContent)).includes(world));
    await click('[data-study="restore-compare"]');
    await click('[data-study="clear-peer"]');
    assert.equal(state().get('against'),null);
    assert.equal(await tab.$('.tc-market-bar [name=against]'),null);
    if(scripting)assert.ok(await tab.evaluate(()=>document.activeElement.contains(document.querySelector('#tc-peer')) && document.activeElement.matches('#tc-peer,.tc-place')));
    await reveal('#tc-peer');
    await tab.select('#tc-peer',peer);
    await click('.tc-pair-form button');
    assert.equal(state().get('against'),peer);
    assert.equal(await tab.$eval('.tc-market-bar [name=against]',n=>n.value),peer);
    if(scripting)assert.ok(await tab.evaluate(()=>document.activeElement.contains(document.querySelector('#tc-peer')) && document.activeElement.matches('#tc-peer,.tc-place')));
    if(pricing){
        await visit(path+'?view=grid&range=7d&against='+peer+'&goal=1000');
        await tab.waitForSelector(ready);
        const views=await tab.$$eval('.tc-study-grid figcaption',list=>list.map(f=>f.firstChild.textContent));
        assert.deepEqual(views.sort(),[peer,world].sort());
        assert.match(await gap(),/Shared weighted average/);
        await visit(path+'?period=7');
        await click('.tc-mark-price[aria-label*="NQ"]',false);
        assert.match(await tab.$eval('.tc-study-head span',n=>n.textContent),/NQ/);
        assert.equal(state().get('quality'),'nq');
        assert.ok(+state().get('goal')>0);
        assert.match(await tab.$eval('.tc-alert-goal',n=>n.textContent),/Any-quality/);
    }
    await visit(path+'?view=overlay&range=7d&against=Aether');
    await tab.waitForSelector(ready);
    assert.match(await tab.$eval('.tc-pair',n=>n.textContent),/Aether on the quick chart/);
    assert.equal(await tab.$('.tc-gap'),null);
    console.log('Paired history, gap statistics, single-market density and quality passed');
};
