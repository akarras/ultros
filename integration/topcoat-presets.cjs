'use strict';
const assert=require('node:assert/strict');
const {join}=require('node:path');

module.exports=async function presets(tab,visit,world,artifacts){
    const viewport=tab.viewport();
    const path='/recipe-analyzer/'+world;
    const open=async()=>{
        const fold='#tc-filter-fold';
        if(await tab.$eval(fold+' summary',s=>!!s.getClientRects().length && !s.parentElement.open)){
            await tab.click(fold+' summary');
        }
        const menu=fold+' [popovertarget=tc-presets]';
        await tab.$eval(menu,n=>n.scrollIntoView({block:'center',behavior:'instant'}));
        await tab.click(menu);
        await tab.waitForSelector('#tc-presets:popover-open',{visible:true});
    };
    try{
        await tab.setViewport({width:320,height:760,isMobile:true,hasTouch:true});
        await tab.setJavaScriptEnabled(false);
        await visit(path+'?q=discard&rank=price');
        await open();
        const choices=await tab.$$eval('#tc-presets nav a',links=>links.map(a=>({
            text:a.firstChild.textContent, detail:a.querySelector('small').textContent, href:a.href
        })));
        assert.equal(choices.length,4);
        assert.equal(choices[1].text,'Realistic crafts');
        assert.match(choices[1].detail,/≥ 30% ROI/);
        assert.ok(choices.every(c=>new URL(c.href).pathname===path && new URL(c.href).searchParams.get('v')==='1'));
        assert.ok(await tab.evaluate(()=>document.documentElement.scrollWidth<=innerWidth+1));
        if(artifacts)await tab.screenshot({path:join(artifacts,'analyzer-presets.png')});
        await tab.keyboard.press('Escape');
        await tab.waitForSelector('#tc-presets',{hidden:true});
        await open();
        const [response]=await Promise.all([
            tab.waitForNavigation({waitUntil:'domcontentloaded'}),tab.click('#tc-presets nav a:nth-child(2)')
        ]);
        assert.equal(response.headers()['x-ultros-renderer'],'server');
        assert.equal(await tab.$eval('#tc-filter-fold [name=roi]',n=>n.value),'30');
        assert.equal(await tab.$eval('#tc-filter-fold [name=vel]',n=>n.value),'1');
        assert.equal(await tab.$eval('#tc-filter-fold [name=q]',n=>n.value),'');
        await tab.setViewport(viewport);
        await visit('/trends/'+world+'?min_sales=3&min_price=145&category=48&sort=spd&show_suspicious=false');
        assert.equal(await tab.$eval('#tc-filter-fold select[name=category]',n=>n.value),'48');
        assert.equal(await tab.$eval('#tc-filter-fold select[name=rank]',n=>n.value),'sales_per_day');
        const gf=await tab.$eval('#tc-filter-fold [name=gf]',n=>JSON.parse(n.value));
        assert.equal(gf.sales_count.value,'3');
        assert.equal(gf.price.value,'145');
        const classic=new URL(await tab.$eval('#tc-analysis .tc-title > a',a=>a.href));
        assert.equal(classic.searchParams.get('category'),'48');
        assert.equal(classic.searchParams.get('show_suspicious'),'false');
        const original=JSON.parse(classic.searchParams.get('gf'));
        assert.equal(original.sales.value,'3');
        assert.equal(original['market-listing'].value,'145');
        console.log('Native preset picker, filter replacement and Trends aliases passed');
    }finally{
        await tab.setJavaScriptEnabled(true);
        await tab.setViewport(viewport);
    }
};
