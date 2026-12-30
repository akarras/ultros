'use strict';
const shard=require('./topcoat-shard.cjs');
const assert = require('node:assert/strict');

// Exercise a real listing book and storage events between two tabs. The
// public URL and the saved inventory must not change during recalculation.
module.exports=async function basketStock(browser,base,world){
    const context=await browser.createBrowserContext();
    const page=await context.newPage();
    const other=await context.newPage();
    const storage='ultros.craft.on_hand.v1';
    const panel='#tc-basket-stock';
    const input=panel+' form input';
    const endpoint='/market-beta/inventory/basket';
    const errors=[], calls=[];
    page.on('request',request=>{
        const args=shard.args(request,'pricing');
        if(args){
            const url=new URL(args[0],base);
            assert.equal(url.pathname,endpoint);
            assert.equal(new URL(request.url()).search,'');
            calls.push({url,body:JSON.parse(args[1])});
        }
    });
    page.on('pageerror',e=>errors.push(e.message));
    const visit=async path=>{
        const res=await page.goto(new URL(path,base).href,{waitUntil:'domcontentloaded'});
        assert.equal(res.headers()['x-ultros-renderer'],'server');
    };
    const save=amount=>other.evaluate((key,amount)=>{
        localStorage.setItem(key,JSON.stringify({5057:amount,5111:77}));
    },storage,amount);
    const needed=n=>page.waitForFunction(n=>document.querySelector('#tc-basket')?.dataset.needed===String(n),{},n);
    const plan=()=>page.$eval('#tc-basket',el=>({
        cost:el.dataset.cost,need:el.dataset.needed,
        offers:[...el.querySelectorAll('tbody tr')].map(row=>row.innerText)
    }));
    const apply=async()=>{
        const [response]=await Promise.all([
            page.waitForResponse(r=>!!shard.args(r.request(),'pricing')),
            page.$eval(panel+' form',form=>form.requestSubmit())
        ]);
        assert.equal(response.status(),200);
        assert.match(response.headers()['cache-control'],/private, no-store/);
        const html=await shard.html(response);
        assert.match(html,/data-snapshot="ready"/);
        assert.doesNotMatch(html,/<html|<script|adsbygoogle/);
    };
    try{
        await page.setCookie(...Object.entries({TOPCOAT:'1',theme_mode:'dark',theme_palette:'ishgard',HIDE_ADS:'true'})
            .map(([name,value])=>({name,value,url:base.href})));
        await page.setViewport({width:360,height:800,isMobile:true,hasTouch:true});
        const path='/item/'+world+'/5057?view=basket&quality=nq&need=';
        await visit(path+6);
        const six=await plan();
        await other.goto(new URL('/privacy',base).href,{waitUntil:'domcontentloaded'});
        await page.bringToFront();
        await visit(path+11);
        const original=await plan();
        const location=page.url();
        await save(5);
        await page.waitForSelector(panel+':not([hidden])');
        assert.match(await page.$eval(panel,n=>n.textContent),/Count only your NQ units/);
        assert.equal(calls.length,0);
        await apply();
        await needed(6);
        assert.deepEqual(await plan(),six);
        assert.equal(page.url(),location);
        assert.deepEqual(calls[0].body,{'5057':5});
        assert.equal(calls[0].url.searchParams.get('need'),'11');
        assert.equal(calls[0].url.searchParams.get('quality'),'nq');
        assert.match(await page.$eval(panel+' [role=status]',p=>p.textContent),/5 from stock · 6 to buy/);
        assert.ok(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth+1));
        await page.$eval(panel+' [data-restore]',b=>b.click());
        assert.deepEqual(await plan(),original);
        await page.$eval(input,el=>{el.value=3;el.dispatchEvent(new Event('input',{bubbles:true}));});
        await apply();
        await needed(8);
        assert.deepEqual(calls[1].body,{'5057':3});
        await save(12);
        await needed(11);
        await page.$eval(panel+' form',f=>f.requestSubmit());
        await page.waitForFunction(()=>!document.querySelector('#tc-basket'));
        assert.match(await page.$eval(panel+' [role=status]',p=>p.textContent),/No purchase needed/);
        assert.equal(calls.length,2);
        assert.equal(page.url(),location);
        await page.reload({waitUntil:'domcontentloaded'});
        assert.deepEqual(await plan(),original);
        assert.equal(calls.length,2);
        assert.deepEqual(await page.evaluate(k=>JSON.parse(localStorage[k]),storage),{'5057':12,'5111':77});
        await save(5);
        await visit('/item/Aether/5057?quantity=11&quality=nq&exclude-worlds=73&exclude-worlds=54');
        await page.waitForSelector(panel+':not([hidden])');
        await apply();
        await needed(6);
        assert.deepEqual(calls[2].url.searchParams.getAll('exclude-worlds'),['73,54']);
        assert.equal(await page.$$eval('.tc-basket-plans a',as=>as.some(a=>a.innerText.includes('Faerie'))),false);
        const shared=page.url();
        for (const amount of [2,5]) {
            await page.$eval(input,(el,n)=>{el.value=n;el.dispatchEvent(new Event('input',{bubbles:true}));},amount);
            await apply();
            await needed(11-amount);
            const {url,body}=calls.at(-1);
            assert.equal(url.searchParams.get('need'),'11');
            assert.deepEqual(url.searchParams.getAll('exclude-worlds'),['73,54']);
            assert.deepEqual(body,{'5057':amount});
            assert.equal(page.url(),shared);
        }
        const otherPlan=await page.$('.tc-basket-plans a[aria-current=false]');
        if(otherPlan){
            const old=await page.$('#tc-basket');
            await otherPlan.evaluate(a=>a.click());
            await page.waitForFunction(el=>!el.isConnected,{},old);
            await needed(6);
            assert.deepEqual(calls[5].body,{'5057':5});
            assert.equal(calls[5].url.searchParams.get('need'),'11');
            assert.deepEqual(calls[5].url.searchParams.getAll('exclude-worlds'),['73,54']);
            assert.equal(page.url(),shared);
            // With stock removed, the same link opens a shareable plan
            // in place without sending a private pricing request.
            await page.click(panel+' [data-restore]');
            await needed(11);
            await require('./topcoat-follow.cjs')(page,'.tc-basket-plans a[aria-current=false][data-topcoat-link=never]');
            assert.ok(new URL(page.url()).searchParams.get('pick'));
            assert.equal(calls.length,6);
        }
        assert.deepEqual(errors,[]);
        console.log('Basket stock, partial use, restoration, shared URLs, coverage and world exclusions passed');
    }finally{await context.close();}
};
