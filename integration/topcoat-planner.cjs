const assert=require('node:assert/strict');
const {join}=require('node:path');

// An ordinary form must work without a runtime. Private quantities and paid
// stacks are POSTed only after an explicit action in the current tab.
module.exports=async function planner(browser,base,world,artifacts){
    const context=await browser.createBrowserContext();
    const page=await context.newPage();
    const errors=[],requests=[],quotes=[];
    const pricing=process.env.TEST_PRICING==='1';
    const path='/recipe/43?world='+world+'&buy-scope=world&quantity=1&shards-exclude=true';
    const check='[data-listing] input[type=checkbox]';
    const goto=async path=>{
        const response=await page.goto(new URL(path,base).href,{waitUntil:'domcontentloaded',timeout:60000});
        assert.equal(response.status(),200,path);
        assert.equal(response.headers()['x-ultros-renderer'],'server',path);
    };
    const see=selector=>page.waitForSelector(selector,{visible:true});
    const click=async selector=>{
        await see(selector);
        await page.$eval(selector,node=>node.scrollIntoView({block:'center'}));
        await page.click(selector);
    };
    const follow=async selector=>Promise.all([page.waitForNavigation({waitUntil:'domcontentloaded'}),click(selector)]);
    const spend=()=>page.$eval('#tc-trip dd',node=>Number(node.textContent.replace(/\D/g,'')));
    const snapshot=async name=>{
        assert.ok(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth+1),name);
        await page.screenshot({path:join(artifacts,'plan-'+name+'.png')});
    };
    page.on('pageerror',e=>errors.push(e.message));
    page.on('request',r=>{
        const uri=new URL(r.url());
        requests.push(uri.pathname);
        if(uri.pathname.endsWith('/43/quote'))quotes.push({url:uri,body:r.postData()});
    });
    page.setDefaultTimeout(25000);
    let listId;
    try{
        await page.setCookie(...Object.entries({TOPCOAT:'1',HOME_WORLD:world,HIDE_ADS:'true',theme_mode:'dark',theme_palette:'ishgard'})
            .map(([name,value])=>({name,value,url:base.href})));
        await page.setViewport({width:1440,height:930});
        await page.setJavaScriptEnabled(false);
        await goto(path);
        await see('input[name=qty_5111]');
        const original=await spend();
        assert.ok(original>0);
        await page.type('input[name=qty_5111]','2');
        await follow('#tc-plan-materials button[type=submit]');
        assert.equal(new URL(page.url()).searchParams.get('owned'),'5111:2');
        if(pricing)assert.deepEqual([original,await spend()],[54,18]);
        await snapshot('materials');
        assert.equal(quotes.length,0);
        await page.setJavaScriptEnabled(true);
        await page.setViewport({width:320,height:810});
        await goto(path);
        await page.evaluate(()=>localStorage.setItem('ultros.craft.on_hand.v1','{"5111":2}'));
        await click('#tc-plan-stock');
        assert.equal(quotes.length,0);
        await follow('.tc-stock-dialog .tc-controls button');
        await see('#tc-plan-table');
        assert.equal(quotes.length,1);
        assert.deepEqual(JSON.parse(quotes[0].body).stock,{5111:2});
        assert.ok(!page.url().includes('5111'));
        assert.equal(await page.$eval('[name=qty_5111]',n=>n.value),'');
        if(pricing)assert.equal(await spend(),18);
        const share=()=>page.$eval('#tc-plan-share',n=>n.href);
        assert.doesNotMatch(await share(),/stock=|owned=|5111/);
        await snapshot('inventory');
        if(pricing){
            const buy='/recipe/43?world='+world+'&buy-scope=datacenter&quantity=14&output-source=buy&include-vendors=false';
            await goto(buy);
            await see(check);
            const before=await spend();
            const stack=await page.$eval('[data-listing]',n=>({...n.dataset}));
            await click(check);
            await see('#tc-paid-balance');
            assert.doesNotMatch(await share(),/purchases=/);
            await follow('#tc-refresh-stops');
            await see(check+':checked');
            assert.equal(await spend(),before);
            const saved=JSON.parse(quotes.at(-1).body).purchases[0];
            assert.equal(saved.id,stack.listing);
            assert.equal(saved.price,Number(stack.price));
            // A previous purchase can have gone from the book. Simulate an
            // old stack at another price with an ID outside JS safe integers.
            await page.evaluate(()=>{
                const key=Object.keys(sessionStorage).find(k=>k.startsWith('ultros.recipe.purchases.v1.'));
                const [stack]=JSON.parse(sessionStorage[key]);
                sessionStorage.setItem(key,JSON.stringify([{...stack,id:'9007199254740993',price:389}]));
            });
            await page.reload({waitUntil:'domcontentloaded'});
            await see('[data-listing="9007199254740993"][data-price="389"] input:checked');
            await snapshot('itinerary');
            await follow('#tc-unlock');
            await see(check);
            assert.equal(await spend(),before);
            assert.ok(!new URL(page.url()).searchParams.has('purchases'));
            await follow('.tc-omit-stop');
            assert.ok(new URL(page.url()).searchParams.has('unavailable'));
            await snapshot('excluded');
        }
        if(process.env.TEST_AUTH==='1'){
            await goto('/test/login?user_id=812741005137630044&username=TopcoatPlan&redirect=/list');
            listId=await page.evaluate(async ({world,name})=>{
                const worlds=await (await fetch('/api/v1/world_data')).json();
                const w=worlds.regions.flatMap(r=>r.datacenters.flatMap(d=>d.worlds)).find(w=>w.name===world);
                const created=await fetch('/api/v1/list/create',{method:'POST',headers:{'Content-Type':'application/json'},
                    body:JSON.stringify({name,wdr_filter:{World:w.id}})});
                if(!created.ok)throw Error('List creation failed');
                return (await (await fetch('/api/v1/list')).json()).find(v=>v.list.name===name).list.id;
            },{world,name:'Planner QA '+Date.now()});
            await goto(path+'&owned=5111%3A2&save=1');
            await page.select('#tc-plan-save select',String(listId));
            const result=await page.$eval('#tc-plan-save form',async f=>{
                const r=await fetch(f.action,{method:'POST',body:new URLSearchParams(new FormData(f)),redirect:'manual'});
                const [,items]=await (await fetch('/api/v1/list/'+f.elements.list.value)).json();
                return {type:r.type,items};
            });
            assert.equal(result.type,'opaqueredirect');
            assert.equal(result.items.find(i=>i.item_id===5111)?.quantity,1,'deduct the allocated ore');
        }
        assert.deepEqual(errors,[]);
        assert.ok(!requests.some(url=>url.endsWith('.wasm')));
        console.log('Topcoat recipe forms, private inventory, paid stack snapshots and project checks passed');
    }finally{
        if(listId)await page.evaluate(async id=>fetch('/api/v1/list/'+id+'/delete',{method:'DELETE'}),listId).catch(()=>{});
        await context.close();
    }
};
