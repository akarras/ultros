'use strict';
const assert=require('node:assert/strict');
const {join}=require('node:path');

module.exports=async function analyzerDefaults(browser,base,world,artifacts){
    const context=await browser.createBrowserContext();
    const tab=await context.newPage();
    const errors=[];
    tab.setDefaultTimeout(22000);
    tab.on('pageerror',e=>errors.push(e.message));
    const url=path=>new URL(path,base).href;
    const visit=async path=>{
        const response=await tab.goto(url(path),{waitUntil:'domcontentloaded',timeout:90000});
        assert.equal(response.headers()['x-ultros-renderer'],'server',path);
        return response;
    };
    const open=async()=>{
        const button=':is(#tc-analysis,#tc-explorer,#tc-exchange) .tc-title .tc-view-button[aria-haspopup=dialog]';
        await tab.waitForSelector(button,{visible:true});
        await tab.click(button);
        await tab.waitForSelector('#tc-views .tc-default-view button',{visible:true});
    };
    const tool='/vendor-sell',key='ultros_tc_view_vendor-sell';
    const path=tool+'/'+world;
    const legacy={name:'ultros_default_vendor-sell',value:encodeURIComponent('?v=1&profit=200'),url:base.href,path:tool};
    const value=()=>tab.$eval('#tc-filters input[name=profit]',n=>n.value);
    const bare=()=>visit(path);
    try{
        await tab.setCookie(...Object.entries({TOPCOAT:'1',theme_mode:'dark',theme_palette:'ishgard',HIDE_ADS:'true',HOME_WORLD:world})
            .map(([name,value])=>({name,value,url:base.href})),legacy);
        await bare();
        assert.equal(await value(),'200');
        await visit(path+'?profit=4200&rank=roi&q=Iron+Ingot&page=4');
        await open();
        await tab.click('.tc-default-view button:first-child');
        await tab.waitForFunction(()=>document.querySelector('#tc-views [role=status]').textContent.includes('Default updated'));
        const saved=(await tab.cookies(url(path))).find(c=>c.name===key);
        assert.equal(saved.path,tool);
        assert.equal(saved.sameSite,'Lax');
        assert.equal((await tab.cookies(url('/item/'+world+'/5057'))).find(c=>c.name===key),undefined);
        if(artifacts)await tab.screenshot({path:join(artifacts,'analyzer-default.png')});
        // A bare URL must follow the saved-view redirect as a runtime POST.
        // Verify the final URL and the original shell, even on a return visit.
        const shell=await tab.$('#ultros-workspace');
        await tab.click('.tc-default-view a');
        await tab.waitForFunction(()=>new URL(location.href).searchParams.get('page')==='1' &&
            !document.querySelector('#tc-views'));
        assert.equal(await value(),'4200');
        assert.ok(await shell.evaluate(el=>el.isConnected));
        await shell.dispose();
        const other=world==='Cactuar'?'Gilgamesh':'Cactuar';
        const result=await visit(tool+'/'+other);
        assert.equal(result.request().redirectChain().length,1);
        assert.equal(await value(),'4200');
        assert.equal(new URL(tab.url()).searchParams.get('page'),'1');
        assert.equal(await tab.$eval('#tc-filters [name=q]',n=>n.value),'Iron Ingot');
        assert.equal(await tab.$eval('#tc-filters [name=world]',n=>n.value),other);
        assert.equal(await tab.$eval('#tc-filters [name=rank]',n=>n.value),'roi');
        assert.equal((await visit(path+'?profit=100')).request().redirectChain().length,0);
        assert.equal(await value(),'100');
        const policy=await tab.evaluate(async path=>{
            const checks=[];
            for(const slug of ['?full=1','?lang=de','?page=1']){
                const r=await fetch(path+slug);
                const url = new URL(r.url);
                checks.push([r.redirected,r.headers.get('x-ultros-renderer'),
                    url.searchParams.get('profit'),url.searchParams.get('lang')]);
                await r.body.cancel();
            }
            return checks;
        },path);
        // A locale on its own still applies the saved grid preference.
        assert.deepEqual(policy,[
            [false,'leptos',null,null],
            [true,'server','4200','de'],
            [false,'server',null,null]
        ]);
        await tab.setJavaScriptEnabled(false);
        await bare();
        assert.equal(await value(),'4200');
        await tab.setJavaScriptEnabled(true);
        await bare();
        await open();
        await tab.click('.tc-default-view button:last-child');
        assert.equal((await tab.cookies(url(path))).some(c=>c.name===key),false);
        assert.equal((await tab.cookies(url(path))).find(c=>c.name===legacy.name).value,legacy.value);
        await bare();
        assert.equal(await value(),'200');
        // Without either default, an applied change survives a new world.
        // Saving a large default reserves the bare entry for a local restore.
        await tab.deleteCookie({name:legacy.name,url:url(path),path:tool});
        const last='ultros_tc_last_vendor-sell';
        const captured=profit=>tab.waitForFunction((name,expected)=>{
            const entry=document.cookie.split('; ').find(c=>c.startsWith(name+'='));
            if(!entry)return false;
            const query=new URLSearchParams(decodeURIComponent(entry.slice(name.length+1)));
            return query.get('profit')===expected && query.get('page')==='1';
        },{},last,profit);
        await visit(path+'?profit=123&buy=world&page=3');
        await captured('123');
        assert.equal((await visit(tool+'/'+other)).request().redirectChain().length,1);
        assert.equal(await value(),'123');
        await visit(path+'?page=1');
        await captured(null);
        await bare();
        assert.equal(new URL(tab.url()).searchParams.get('profit'),null);
        const wide='0'.repeat(4096)+'234';
        await visit(path+'?profit='+wide+'&buy=world');
        await open();
        await tab.click('.tc-default-view button:first-child');
        await tab.waitForFunction(name=>document.cookie.includes(name+'=local-storage'),{},key);
        await visit(path+'?profit=345');
        await captured('345');
        await visit(tool+'/'+other+'?lang=de');
        await tab.waitForFunction(expected=>new URL(location.href).searchParams.get('profit')===expected,{},wide);
        const restored=new URL(tab.url());
        assert.equal(restored.pathname,tool+'/'+other);
        assert.equal(restored.searchParams.get('lang'),'de');
        assert.equal(restored.searchParams.get('page'),'1');
        for(const [grid,start,target,nonGrid,field,expected,local] of [
            ['items','/items?category=Metal&min-ilvl=130','/items/category/48','/items/jobset/SAM/set/770','min-ilvl','130','category'],
            ['currency-exchange','/currency-exchange/25?currency_amount=2345&show=all','/currency-exchange/25','/currency-exchange','show','all','currency_amount']
        ]){
            await tab.setCookie({name:'ultros_default_'+grid,value:encodeURIComponent('?v=1&window=30&metrics=market-listing'),url:base.href,path:'/'+grid});
            const checkOther=async()=>{
                const r=await visit(nonGrid);
                assert.equal(r.request().redirectChain().length,0,nonGrid);
                assert.equal(await tab.$('.tc-title button.tc-view-button[aria-haspopup=dialog]'),null);
            };
            await checkOther();
            await visit(start+'&world='+world);
            await open();
            await tab.click('.tc-default-view button:first-child');
            await tab.waitForFunction(()=>document.querySelector('#tc-views [role=status]').textContent.includes('Default updated'));
            const link=new URL(await tab.$eval('.tc-default-view a',a=>a.href));
            assert.equal(link.pathname,start.split('?')[0]);
            assert.equal(link.searchParams.get('world'),world);
            assert.equal(link.searchParams.get(local),null);
            const result=await visit(target+'?world='+other);
            assert.equal(result.request().redirectChain().length,1,target);
            const location=new URL(tab.url());
            assert.equal(location.pathname,target);
            assert.equal(location.searchParams.get('world'),other);
            assert.equal(location.searchParams.get('page'),'1');
            assert.equal(location.searchParams.get(field),expected);
            assert.equal(location.searchParams.get(local),null);
            const explicit=await visit(target+'?page=1');
            assert.equal(explicit.request().redirectChain().length,0);
            await checkOther();
        }
        assert.deepEqual(errors,[]);
        console.log('Analyzer defaults follow markets, respect shared links and restore classic preferences after clearing');
    }finally{
        await context.close();
    }
};
