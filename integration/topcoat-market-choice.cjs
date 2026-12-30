'use strict';
const assert=require('node:assert/strict');

module.exports=async function chooseMarket(browser,base,world,artifacts){
    const context=await browser.createBrowserContext();
    const tab=await context.newPage(), errors=[];
    try{
        tab.setDefaultTimeout(24000);
        tab.on('pageerror',e=>errors.push(e.message));
        const go=async path=>{
            const r=await tab.goto(new URL(path,base).href,{waitUntil:'domcontentloaded',timeout:90000});
            assert.equal(r.status(),200);
            assert.equal(r.headers()['x-ultros-renderer'],'server');
        };
        const {regions}=await (await fetch(new URL('/api/v1/world_data',base))).json();
        const area=regions.find(r=>r.datacenters.some(dc=>dc.worlds.some(w=>w.name===world)));
        const dc=area.datacenters.find(d=>d.worlds.some(w=>w.name===world));
        const choice='button[form=tc-choose-area][value="'+world+'"]';
        const tools='#tc-analysis .tc-section-tabs';
        async function checkTools(){
            assert.ok(await tab.$eval(tools,nav=>{
                const links=[...nav.querySelectorAll('a')];
                return nav.scrollWidth<=nav.clientWidth+1 &&
                    links.filter(a=>a.getAttribute('aria-current')==='true').length===1 &&
                    new Set(links.map(a=>a.pathname)).size===9 &&
                    links.every(a=>a.checkVisibility() && a.getBoundingClientRect().right<=innerWidth+1);
            }), 'All nine analyzer choices should be visible and fit');
        }
        const hasHome=async()=> (await context.cookies()).some(cookie=>cookie.name==='HOME_WORLD');
        await tab.setCookie(...Object.entries({TOPCOAT:'1',theme_mode:'dark',PRICE_ZONE:dc.name,HIDE_ADS:'true'})
            .map(([name,value])=>({name,value,url:base.href})));
        await tab.setViewport({width:1380,height:860});
        await go('/recipe-analyzer?q=Iron&rank=cost&dir=asc&buy=world&page=3');
        await tab.waitForSelector(choice,{visible:true});
        assert.equal(await tab.$eval('.tc-area-grid input:checked',r=>r.value),area.name);
        assert.equal(await tab.$('#tc-column-filters,#tc-trades,.tc-deferred'),null);
        assert.equal(await tab.$('link[href*="workspace-account.css"],link[href*="workspace-local.css"]'),null);
        const buttons=await tab.$$eval('.tc-data-centers button',nodes=>nodes.map(b=>b.value));
        const worlds=regions.flatMap(a=>a.datacenters.flatMap(d=>d.worlds.map(w=>w.name)));
        assert.deepEqual(buttons.sort(),worlds.sort());
        await checkTools();
        await tab.screenshot({path:artifacts+'/choose-world.png'});
        if(regions.length>1){
            await tab.focus('.tc-area-grid input:checked');
            await tab.keyboard.press('ArrowRight');
            assert.notEqual(await tab.$eval('.tc-area-grid input:checked',n=>n.value),area.name);
            await tab.keyboard.press('ArrowLeft');
        }
        await tab.focus(choice);
        const [response]=await Promise.all([
            tab.waitForNavigation({waitUntil:'domcontentloaded',timeout:90000}),tab.keyboard.press('Enter')
        ]);
        assert.equal(response,null,'Choosing a world should keep the document');
        await tab.waitForSelector('#tc-analysis [name=world] option[selected]');
        const selected=new URL(tab.url()).searchParams;
        assert.equal(selected.get('world'),world);
        assert.equal(selected.get('q'),'Iron');
        assert.equal(selected.get('buy'),'world');
        assert.equal(selected.get('rank'),'cost');
        assert.equal(selected.get('dir'),'asc');
        assert.equal(selected.has('page'),false);
        assert.equal(await hasHome(),false);
        assert.equal(await tab.$('#tc-market-choice'),null);
        assert.equal(await tab.$eval('#tc-analysis [name=world]',el=>el.value),world);

        await tab.setViewport({width:320,height:760,isMobile:true,hasTouch:true});
        await tab.setJavaScriptEnabled(false);
        await go('/venture-analyzer?q=Iron');
        assert.ok(await tab.evaluate(()=>document.documentElement.scrollWidth<=innerWidth+1));
        assert.ok(await tab.$eval(choice,b=>b.getBoundingClientRect().height>=43));
        assert.ok(await tab.$eval('.tc-tools .tc-world',link=>link.scrollWidth<=link.clientWidth+1 &&
            link.getBoundingClientRect().height>=44), 'Show the complete Set world control without scripts');
        await tab.screenshot({path:artifacts+'/choose-world-mobile.png'});
        await tab.focus(tools+' summary');
        await tab.keyboard.press('Enter');
        await checkTools();
        await tab.keyboard.press('Tab');
        assert.ok(await tab.evaluate(()=>document.activeElement.pathname==='/vendor-resale'));
        await tab.select('.tc-choose-world select',world);
        await Promise.all([tab.waitForNavigation({waitUntil:'domcontentloaded'}),tab.click('.tc-choose-world button')]);
        assert.equal(new URL(tab.url()).searchParams.get('world'),world);
        assert.equal(new URL(tab.url()).searchParams.get('q'),'Iron');
        await tab.click(tools+' summary');
        await checkTools();
        await Promise.all([tab.waitForNavigation({waitUntil:'domcontentloaded'}),
            tab.click(tools+' a[href^="/vendor-sell/"]')]);
        assert.equal(new URL(tab.url()).pathname,'/vendor-sell/'+world);
        assert.equal(await hasHome(),false);
        // A shared link can override both an obsolete market query and the
        // saved language. Keep those choices on the next filter submission.
        await tab.setCookie({name:'i18n_pref_locale',value:'de',url:base.href});
        const other=world==='Jenova'?'Gilgamesh':'Jenova';
        for(const scripts of [false,true]){
            await tab.setJavaScriptEnabled(scripts);
            await go('/trends/'+encodeURIComponent(world)+'?world='+other+'&lang=ja&window=30');
            if(scripts)await tab.waitForSelector('#tc-appearance:not([hidden])');
            assert.equal(await tab.$eval('#tc-filters [name=world]',n=>n.value),world);
            const [response]=await Promise.all([
                tab.waitForNavigation({waitUntil:'domcontentloaded'}),
                tab.$eval('#tc-filters',form=>{
                    form.elements.namedItem('window').value='7';
                    form.requestSubmit();
                })
            ]);
            if(scripts)assert.equal(response,null);
            else assert.equal(response.headers()['x-ultros-renderer'],'server');
            // Topcoat first saves the scroll position in the old address.
            if(scripts)await tab.waitForFunction(()=>new URLSearchParams(location.search).get('window')==='7');
            const params=new URL(await tab.evaluate(()=>location.href)).searchParams;
            assert.deepEqual(params.getAll('lang'),['ja']);
            assert.equal(params.get('world'),world);
            assert.equal(params.get('window'),'7');
            assert.equal(await tab.$eval('html',html=>html.lang),'ja');
        }
        assert.deepEqual(errors,[]);
        console.log('Market selection by region, keyboard, filters and no-script world list passed');
    }finally{await context.close();}
};
