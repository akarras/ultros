'use strict';
const shard=require('./topcoat-shard.cjs');
const assert=require('node:assert/strict');

// Read the seller fixture only. Never create or confirm synthetic offers
// through the public API. A second account controls the privacy check.
module.exports=async function detail(browser,base,seller){
    assert.ok(['127.0.0.1','localhost','[::1]'].includes(base.hostname));
    const context=await browser.createBrowserContext();
    const errors=[];
    const go=(page,path)=>page.goto(new URL(path,base).href,{waitUntil:'domcontentloaded',timeout:65000});
    const login=(page,user)=>go(page,'/test/login?user_id='+user+'&username='+
        (user===seller ? 'TopcoatSeller' : 'OtherBuyer')+'&redirect=/list');
    try {
        const page=await context.newPage();
        page.setDefaultTimeout(25000);
        page.on('pageerror',err=>errors.push(err.message));
        await page.setCookie(...Object.entries({TOPCOAT:'1',theme_mode:'dark',HIDE_ADS:'true'})
            .map(([name,value])=>({name,value,url:base.href})));
        await login(page,seller);
        const data=await page.evaluate(async()=>{
            const {retainers}=await (await fetch('/api/v2/user/retainer/listings')).json();
            const all=retainers.flatMap(([,group])=>group);
            const pending=row=>row.id.source==='in_game';
            const selected=all.find(([,rows])=>rows.some(pending))||all.find(([,rows])=>rows.length);
            if(!selected)return null;
            const [retainer,rows]=selected;
            const {listings}=await (await fetch('/api/v1/retainer/listings/'+retainer.id)).json();
            return {retainer,total:rows.length,private:rows.filter(pending).length,public:listings.length};
        });
        if(!data)return;
        const {id,name,world_id}=data.retainer;
        const path='/retainers/listings/'+id;
        const report='/market-beta/retainers/'+id+'/report';
        const live=()=>page.waitForSelector('#tc-live-status.tc-online');
        const pause=()=>page.click('#tc-live-toggle');
        async function open(owner) {
            const r=await go(page,path);
            assert.equal(r.headers()['x-ultros-renderer'],'server');
            assert.match(r.headers()['cache-control'],/no-store/);
            await live();
            assert.equal(await page.$eval('#tc-page h1',el=>el.textContent),name);
            const expected=owner?data.total:data.public;
            assert.equal((await page.$$('#tc-retainer-report tbody tr')).length,Math.min(expected,40));
            const watch=await page.$eval('#tc-retainer-report',s=>JSON.parse(s.dataset.subscription));
            assert.deepEqual(watch.AddSubscribe.filter.And,[{World:{World:world_id}},{Retainer:name}]);
            if(!owner || data.total<=40){
                assert.equal((await page.$$('[data-listing-source=in-game]')).length,owner?data.private:0);
            }
            assert.ok(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth+1));
        }
        await open(true);
        await pause();
        assert.equal(await page.$eval('#tc-live-status',el=>el.textContent),'Paused');
        const [refresh]=await Promise.all([page.waitForResponse(r=>shard.args(r.request(),'retainers/report')?.[0]===report),pause()]);
        assert.equal(refresh.status(),200);
        assert.match(refresh.headers()['cache-control'],/no-store/);
        const html=await shard.html(refresh);
        assert.doesNotMatch(html,/<script|<html|adsbygoogle/);
        assert.match(html,new RegExp('data-seller="'+id+'"'));
        if(data.private && data.total<=40)assert.match(html,/data-listing-source="in-game"/);
        await page.waitForFunction(()=>document.querySelector('#tc-live-status').textContent.startsWith('Live · '));
        await page.waitForSelector('td[data-column="Unit price"] .tc-copy-row:not([hidden])');
        await page.waitForSelector('#tc-retainer-report .tc-list-pick');
        await page.setViewport({width:320,height:720,hasTouch:true,isMobile:true});
        await page.waitForSelector('#tc-retainer-report tbody tr');
        const positions=await page.$eval('#tc-retainer-report tbody tr',row=>
            ['[data-column=Quantity]','[data-column="Unit price"]','[data-column=Total]','[data-listing-source]']
                .map(selector=>row.querySelector(selector).getBoundingClientRect().top));
        assert.ok(positions[0]===positions[1] && positions[1]===positions[2] && positions[2]<positions[3],
            'On mobile, show quantity, unit price and stack total together before the source');
        await live();
        const another=await context.newPage();
        await login(another,Date.now());
        await page.bringToFront();
        await page.waitForFunction(()=>document.querySelector('#tc-live-status').textContent.includes('Account changed'));
        assert.equal(await page.$('#tc-retainer-report tr'),null);
        await open(false);
        const cookies=await context.cookies();
        await context.deleteCookie(...cookies.filter(c=>!['TOPCOAT','HIDE_ADS','theme_mode'].includes(c.name)));
        await open(false);
        assert.equal(await page.$eval('.tc-tools',el=>el.dataset.viewer),'');
        await pause();
        const [publicReport]=await Promise.all([page.waitForResponse(r=>shard.args(r.request(),'retainers/report')?.[0]===report),pause()]);
        assert.equal(publicReport.status(),200);
        assert.doesNotMatch(await shard.html(publicReport),/data-listing-source="in-game"/);
        assert.deepEqual(errors,[]);
        console.log('Individual shop live refresh, owner, account change and guest passed ('+data.private+' pending offers)');
    }finally{await context.close();}
};
