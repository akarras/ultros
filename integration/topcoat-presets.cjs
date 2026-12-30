'use strict';
const assert=require('node:assert/strict');
const {join}=require('node:path');

module.exports=async function presets(tab,visit,world,artifacts){
    const viewport=tab.viewport();
    const path='/recipe-analyzer/'+world;
    const open=async()=>{
        const menu='#tc-filters [popovertarget=tc-presets]';
        await tab.$eval(menu,n=>n.scrollIntoView({block:'center',inline:'center',behavior:'instant'}));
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
        assert.equal(await tab.$eval('#tc-filters [name=roi]',n=>n.value),'30');
        assert.equal(await tab.$eval('#tc-filters [name=vel]',n=>n.value),'1');
        assert.equal(await tab.$eval('#tc-filters [name=q]',n=>n.value),'');
        await tab.setViewport(viewport);
        await visit('/flip-finder/'+world);
        await open();
        const flips=await tab.$$eval('#tc-presets nav a',links=>links.map(a=>a.href));
        const classicFlips=flips.map(href=>new URL(href)).filter(url=>url.searchParams.get('v')==='1');
        assert.equal(classicFlips.length,6);
        assert.ok(classicFlips.every(url=>url.searchParams.get('last-sold')==='1d'));
        const highReturn=classicFlips.find(url=>url.searchParams.get('roi')==='500');
        assert.equal(highReturn.searchParams.get('profit'),'200000');
        await visit(highReturn.pathname+highReturn.search);
        assert.equal(await tab.$eval('#tc-filters [name=roi]',n=>n.value),'500');
        await visit('/trends/'+world+'?min_sales=3&min_price=145&category=48&sort=spd&show_suspicious=false');
        assert.equal(await tab.$eval('#tc-filters select[name=category]',n=>n.value),'48');
        assert.equal(await tab.$eval('#tc-filters select[name=rank]',n=>n.value),'sales_per_day');
        const gf=await tab.$eval('#tc-filters [name=gf]',n=>JSON.parse(n.value));
        assert.equal(gf.sales_count.value,'3');
        assert.equal(gf.price.value,'145');
        const classic=new URL(await tab.$eval('.tc-tools .tc-mode',a=>a.href));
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
