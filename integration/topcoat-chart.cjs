'use strict';
const assert = require('node:assert/strict');

module.exports=async function chartHistory(tab,visit,market,scripting){
    const path='/item/'+market+'/5057';
    const pricing=process.env.TEST_PRICING==='1';
    const chart='.tc-study';
    const route=()=>new URL(tab.url()).searchParams;
    const ready=chart+(scripting?'[data-active]':'');
    const key=value=>chart+' [data-study="'+value+'"]';
    const nav=selector=>Promise.all([
        tab.waitForNavigation({waitUntil:'domcontentloaded',timeout:60000}),
        tab.click(selector)
    ]);
    await visit(path+'?period=7');
    assert.equal(await tab.$('link[href*="workspace-study.css"]'),null);
    assert.equal(await tab.$(chart),null);
    await nav('.tc-chart-more');
    await tab.waitForSelector(ready);
    assert.equal(route().get('range'),'7d');
    assert.ok(await tab.$(key('price')+'[aria-current=true]'));
    assert.ok(await tab.$('link[href*="workspace-study.css"]'));
    let book=await tab.$('#listings');
    const click=async (name, selector=key(name))=>{
        const folded=await tab.$eval(selector,a=>{
            const options=a.closest('.tc-study-options,.tc-study-plan');
            if(!options || options.open || !options.querySelector('summary').checkVisibility()) return null;
            return options.matches('.tc-study-plan')?'.tc-study-plan':'.tc-study-options';
        });
        // Puppeteer counts the area behind the fixed phone navigation as
        // visible. Center the intended control and verify the disclosure
        // actually opened before following any of its links.
        const center=selector=>tab.$eval(selector,el=>el.scrollIntoView({block:'center',behavior:'instant'}));
        if(folded) {
            await center(folded+' summary');
            await tab.click(folded+' summary');
            assert.ok(await tab.$eval(folded,n=>n.open));
        }
        await center(selector);
        if(!scripting) return nav(selector);
        const previous=await tab.$(chart);
        const [part]=await Promise.all([
            tab.waitForResponse(r=>r.request().headers()['x-ultros-market']==='chart',{timeout:45000}),
            tab.click(selector)
        ]);
        assert.equal(part.status(),200);
        assert.match(part.headers()['cache-control'],/no-store/);
        const html=await part.text();
        assert.match(html,/^<section id="market-history"/);
        assert.doesNotMatch(html,/<script|<html|id="listings"|id="overview"|adsbygoogle/);
        await tab.waitForFunction(old=>!old.isConnected,{},previous);
        await tab.waitForSelector(ready);
        assert.ok(await book.evaluate(n=>n.isConnected),'only chart panel should change');
    };
    const points=()=>tab.$eval('.tc-probe',e=>JSON.parse(e.dataset.points));
    const mode=()=>tab.$eval('.tc-probe',e=>e.dataset.mode);
    const active=async keyName=>tab.$eval(key(keyName),a=>a.getAttribute('aria-current')==='true');
    const setGoal = async value=>{
        await tab.$eval('#tc-goal-price',(el,n)=>{el.value=String(n);},value);
        await click('goal','.tc-goal-form button');
        assert.equal(route().get('goal'),String(value));
        assert.ok((await tab.$eval('.tc-plan-summary',n=>n.textContent)).includes(value.toLocaleString('en')));
        assert.equal(await tab.$eval('#tc-goal-price',el=>el.value),String(value));
        if (scripting) {
            assert.equal(await tab.evaluate(()=>document.activeElement.id),'tc-goal-price');
            assert.equal(await tab.$eval('.tc-market-bar [name=goal]',el=>el.value),String(value));
        }
    };
    await setGoal(2147483647);
    const alert = new URL(await tab.$eval('.tc-alert-goal',a=>a.href));
    assert.equal(alert.pathname,'/alerts');
    assert.equal(alert.searchParams.get('price'),'2147483647');
    assert.equal(alert.searchParams.get('item'),'5057');
    assert.equal(alert.searchParams.get('market'),market);
    if(pricing){
        assert.equal(await tab.$eval('.tc-goal-out',e=>e.textContent),'Goal above chart');
        assert.equal(await tab.$('.tc-scene [stroke="#66d9ff"]'),null);
        const prices=(await points()).flatMap(p=>p[4].map(v=>v[1]/100));
        const middle=Math.round(prices.sort((a,b)=>a-b)[Math.floor(prices.length/2)]);
        await setGoal(middle);
        assert.ok(await tab.$('.tc-scene [stroke="#66d9ff"]'));
        assert.match(await tab.$eval('.tc-goal-info',n=>n.textContent),/weighted averages/);
        assert.ok(await tab.evaluate(()=>document.documentElement.scrollWidth<=innerWidth+1));
    }
    await click('candles');
    assert.equal(route().get('mode'),'candles');
    assert.ok(route().has('goal'));
    if(pricing) assert.match(await tab.$eval('.tc-goal-info',n=>n.textContent),/closing prices/);
    await click('clear-goal');
    assert.equal(route().has('goal'),false);
    assert.equal(await tab.$('.tc-goal-info'),null);
    if(!pricing){
        assert.ok(await tab.$(chart+' svg, '+chart+' .tc-note'));
        return;
    }
    const candles=await points();
    assert.ok(candles.some(p=>p[4].some(d=>d.length===8 && d[5]>=d[7] && d[7]>=d[6])));
    if(!scripting){
        await click('values');
        assert.ok(await tab.$('#tc-readings tbody th'));
        assert.match(await tab.$eval('#tc-readings tbody',el=>el.innerText),/open .+ high .+ low .+ close /);
        await click('density');
        assert.equal(await mode(),'density');
        assert.ok(await tab.$('.tc-scene svg path'));
        return;
    }
    await click('range');
    assert.equal(await mode(),'range');
    assert.ok((await points()).some(p=>p[4].some(d=>d.length===7 && d[4]<=d[5] && d[5]<=d[6])));
    await click('density');
    assert.equal(await mode(),'density');
    assert.equal(await tab.$(key('Listing floor')),null);
    await tab.goBack();
    await tab.waitForSelector('.tc-probe[data-mode=range]');
    assert.equal(route().get('mode'),'range');
    await click('price');
    await click('% change');
    assert.equal(await tab.$(key('Listing floor')),null);
    const slider='.tc-probe input[type=range]';
    await tab.focus(slider);
    await tab.keyboard.press('Home');
    await tab.waitForFunction(()=>document.querySelector('.tc-probe input').value==='0');
    assert.match(await tab.$eval(slider,i=>i.getAttribute('aria-valuetext')),/0\.00%/);
    const step=name=>'.tc-read-steps button[aria-label="'+name+' reading"]';
    const value=()=>tab.$eval(slider,n=>n.valueAsNumber);
    const max=await tab.$eval(slider,n=>Number(n.max));
    assert.equal(await tab.$eval(step('Previous'),n=>n.getAttribute('aria-disabled')),'true');
    await tab.click(step('Next'));
    assert.equal(await value(),1);
    assert.equal(await tab.$eval('.tc-reading-index',n=>n.textContent),'2 / '+(max+1).toLocaleString("en"));
    assert.match(await tab.$eval('.tc-read-steps output',n=>n.textContent),/^Reading 2 of /);
    await tab.focus(step('Previous'));
    await tab.keyboard.press('Enter');
    assert.equal(await value(),0);
    await tab.focus(slider);
    await tab.keyboard.press('PageUp');
    assert.equal(await value(),Math.min(10,max));
    await tab.keyboard.press('PageDown');
    assert.equal(await value(),0);
    await tab.$eval('.tc-slice',el=>el.scrollIntoView({block:'center',behavior:'instant'}));
    await tab.click('.tc-slice [data-edge=from]');
    assert.equal(await tab.$eval('.tc-slice [data-edge=from]',a=>a.getAttribute('aria-pressed')),'true');
    await tab.focus(slider);
    await tab.keyboard.press('PageUp');
    await tab.click('.tc-slice [data-edge=to]');
    await click('zoom');
    assert.ok(Number(route().get('from'))<Number(route().get('to')));
    assert.equal(route().get('range'),null);
    await click('1mo');
    assert.equal(route().get('range'),'1mo');
    assert.equal(route().get('from'),null);
    await click('% change');
    await click('hq');
    assert.equal(route().get('hq'),'true');
    assert.equal(await tab.$eval('.tc-market-bar [name=hq]',i=>i.value),'true');
    assert.ok(await active('hq'));
    await click('values');
    assert.ok(await tab.$('#tc-readings th[scope=row]'));
    await visit('/item/Aether/5057?mode=range&view=grid&group=world&range=7d');
    await tab.waitForSelector(ready);
    book=await tab.$('#listings');
    const names=await tab.$$eval('.tc-study-grid figcaption',list=>list.map(f=>f.firstChild.textContent));
    assert.ok(names.length>1);
    await click('Separate scales');
    assert.equal(route().get('cellscale'),'true');
    await click('overlay');
    await click('isolate');
    assert.equal((await tab.$$('.tc-series-control a[aria-current=true]')).length,1);
    await click('reset-markets');
    assert.equal(route().get('show'),null);
    assert.ok(await tab.$('.tc-study-plot svg path'));
    assert.ok(await tab.evaluate(()=>document.documentElement.scrollWidth<=innerWidth+1));
    console.log('Chart links, quality, keyboard, fragment replacement, Back, grid and selection passed');
};
