const shard=require('./topcoat-shard.cjs');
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
    const follow=async selector=>require('./topcoat-follow.cjs').landed(page,()=>click(selector),selector);
    const spend=()=>page.$eval('#tc-trip dd',node=>Number(node.textContent.replace(/\D/g,'')));
    const query=()=>new URL(page.url()).searchParams;
    const link=async selector=>new URL(await page.$eval(selector,a=>a.href));
    const checkMobileTable=async selector=>{
        await see(selector);
        assert.ok(await page.$eval(selector,table=>{
            const wrap=table.closest('.tc-scroll');
            return wrap.scrollWidth<=wrap.clientWidth+1 && [...table.tBodies[0].rows].every(row=>{
                const name=row.querySelector('th a');
                return row.cells[0].clientWidth>150 && name.clientHeight<70 &&
                    [...row.cells].every(c=>c.getBoundingClientRect().right<=innerWidth+1);
            });
        }),selector+' should fit the screen and keep the item name legible');
    };
    const snapshot=async name=>{
        assert.ok(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth+1),name);
        await page.screenshot({path:join(artifacts,'plan-'+name+'.png')});
    };
    page.on('pageerror',e=>errors.push(e.message));
    page.on('request',r=>{
        const uri=new URL(r.url());
        requests.push(uri.pathname);
        const args=shard.args(r,'pricing');
        if(args && new URL(args[0],base).pathname.endsWith('/43/quote'))quotes.push({url:uri,body:args[1]});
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
        // The quick summary uses unit prices. Switching back must keep the
        // exact shopping request, including manually allocated items.
        await follow('#tc-plan-estimate');
        assert.equal(query().get('batches'),'1');
        assert.equal(query().get('market'),world);
        assert.equal(await page.$eval('[name=shards-exclude]',n=>n.value),'true');
        await follow('#tc-estimate-plan');
        assert.equal(query().get('owned'),'5111:2');
        assert.equal(query().get('world'),world);
        assert.equal(query().get('buy-scope'),'world');
        if(pricing)assert.equal(await spend(),18);
        if(pricing)assert.equal((await link('#tc-stops a[href*="view=sources"]')).hash,'#tc-vendors');
        const other='.tc-plan-comparison a[aria-current="false"]';
        const quoted=await page.$eval(other+' strong',n=>Number(n.textContent.replace(/\D/g,'')));
        await follow(other);
        assert.equal(query().get('route'),'home');
        assert.equal(await spend(),quoted);
        await follow(other);
        assert.equal(query().get('owned'),'5111:2');
        // Recipe 43 makes ingots, not ore. An obsolete craft choice must
        // leave the finished-item plan usable without claiming a free craft.
        await goto(path+'&output-source=buy&craft=5111%3A43');
        await see('#tc-plan-table [data-material="5057"]');
        assert.equal(await spend(),quoted);
        assert.equal(await page.$(other+' strong'),null);
        await follow(other);
        await see('#tc-plan-results [role=alert]');
        assert.equal(quotes.length,0);
        await page.setJavaScriptEnabled(true);
        await page.setViewport({width:320,height:810});
        await goto('/recipe/43?market=Aether&batches=6');
        await see('#tc-estimate-table .tc-list-pick');
        await checkMobileTable('#tc-estimate-table');
        const plan=await link('#tc-estimate-plan');
        if(world==='Gilgamesh')assert.equal(plan.searchParams.get('world'),world);
        assert.equal(plan.searchParams.get('buy-scope'),'datacenter');
        assert.equal(plan.searchParams.get('quantity'),'6');
        if(pricing){
            const ore='#tc-estimate-table tr:has([data-list-item="5111"])';
            assert.equal((await link(ore+' a[href*="view=sources"]')).hash,'#tc-vendors');
            assert.match(await page.$eval(ore+' td:last-child',td=>td.textContent),/NPC shop/);
            assert.equal(await page.$eval('#tc-estimate .tc-stats div:nth-child(3) dd',n=>n.textContent),'64');
        }
        await snapshot('estimate');
        if(pricing){
            // Cactuar's fixture has no ore for sale. No quote is different
            // from free ingredients. Enabling shops must preserve demand.
            await goto('/recipe/43?market=Cactuar&batches=3&shards-exclude=true&include-vendors=false');
            const summary=()=>page.$$eval('#tc-estimate dd',cells=>cells.slice(0,3).map(c=>c.textContent));
            assert.deepEqual(await summary(),['3','—','—']);
            await follow('#tc-estimate a[href*="include-vendors=true"]');
            assert.equal(query().get('market'),'Cactuar');
            assert.deepEqual(await summary(),['3','162','54']);
        }
        await goto('/recipe/192?world='+world+'&buy-scope=datacenter&quantity=3&craft=5057%3A43&shards-exclude=true');
        await see('#tc-plan-table .tc-list-pick');
        await checkMobileTable('#tc-plan-table');
        await see('#tc-plan-stock');
        const pending='#tc-plan-options .tc-plan-pending';
        assert.equal(await page.$eval(pending,n=>n.hidden),true);
        await page.select('#tc-plan-options [name=output-source]','buy');
        await see(pending);
        await click(pending+' button');
        assert.equal(await page.$eval('#tc-plan-options [name=output-source]',n=>n.value),'craft');
        assert.equal(await page.$eval(pending,n=>n.hidden),true);
        await page.type('#tc-plan-table [name=qty_5111]','3');
        await click('#tc-plan-materials .tc-plan-pending button');
        assert.equal(await page.$eval('#tc-plan-table [name=qty_5111]',n=>n.value),'');
        const step=await link('.tc-craft-order a[href^="/recipe/43"]');
        assert.equal(step.searchParams.get('world'),world);
        assert.equal(step.searchParams.get('buy-scope'),'datacenter');
        assert.equal(step.searchParams.get('quantity'),'6');
        assert.equal(step.searchParams.get('shards-exclude'),'true');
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
        const inventory=await context.newPage();
        try{
            await inventory.goto(new URL('/privacy',base).href,{waitUntil:'domcontentloaded'});
            await page.bringToFront();
            for(const amount of [1,0]){
                await require('./topcoat-follow.cjs').landed(page,()=>inventory.evaluate(n=>{
                    const key='ultros.craft.on_hand.v1';
                    if(n)localStorage.setItem(key,JSON.stringify({5111:n}));
                    else localStorage.removeItem(key);
                },amount),'stock changed in another tab');
                await see('#tc-plan-table');
                assert.deepEqual(JSON.parse(quotes.at(-1).body).stock,amount?{5111:amount}:{});
                assert.equal(await page.$eval('[name=qty_5111]',n=>n.placeholder),String(amount));
                assert.doesNotMatch(await share(),/stock=|owned=|5111/);
            }
            assert.equal(await spend(),original);
        }finally{await inventory.close();}
        if(pricing){
            const buy='/recipe/43?world='+world+'&buy-scope=datacenter&quantity=14&output-source=buy&include-vendors=false';
            // Let a world edit beat the module's download. Purchases still
            // belong to the quote on screen, even before that draft is undone.
            const early=await page.evaluateOnNewDocument(() => {
                const observer=new MutationObserver(()=>{
                    if(!document.getElementById('tc-plan-message'))return;
                    observer.disconnect();
                    const field=document.querySelector('#tc-plan-options [name=world]');
                    field.value=[...field.options].find(o=>o.value!==field.value).value;
                });
                observer.observe(document,{subtree:true,childList:true});
            });
            try { await goto(buy); }
            finally { await page.removeScriptToEvaluateOnNewDocument(early.identifier); }
            await see(check);
            await see(pending);
            const before=await spend();
            const stack=await page.$eval('[data-listing]',n=>({...n.dataset}));
            assert.ok(await page.$eval(check,async input=>{
                const write=Storage.prototype.setItem;
                try{
                    Storage.prototype.setItem=()=>{throw new DOMException('Storage full','QuotaExceededError');};
                    input.click();
                    await Promise.resolve();
                    return !input.checked && document.querySelector('#tc-paid-balance').hidden &&
                        !new FormData(document.querySelector('#tc-plan-options')).has('purchases') &&
                        /Could not save/.test(document.querySelector('#tc-purchase-message').textContent);
                }finally{Storage.prototype.setItem=write;}
            }),'A rejected storage write must not count toward the paid balance');
            await click(check);
            await see('#tc-paid-balance');
            const purchaseKey='ultros.recipe.purchases.v2.43.'+world+'.true.false';
            assert.ok(await page.evaluate(key=>sessionStorage.getItem(key),purchaseKey));
            await click(pending+' button');
            assert.equal(await page.$eval('#tc-plan-options',form=>form.elements.world.value),world);
            const purchase=()=>page.$eval('#tc-plan-options',form=>new FormData(form).get('purchases'));
            assert.equal(await purchase(),'1');
            assert.equal(await page.$eval('#tc-paid-balance strong',n=>Number(n.textContent.replace(/\D/g,''))),
                Number(stack.quantity)*Number(stack.price));
            await click(check);
            await page.waitForSelector('#tc-paid-balance',{hidden:true});
            assert.equal(await purchase(),null);
            assert.equal(query().has('purchases'),false);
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
            await page.evaluate(key=>{
                const [stack]=JSON.parse(sessionStorage[key]);
                sessionStorage.setItem(key,JSON.stringify([{...stack,id:'9007199254740993',price:389}]));
            },purchaseKey);
            await page.reload({waitUntil:'domcontentloaded'});
            await see('[data-listing="9007199254740993"][data-price="389"] input:checked');
            assert.equal(await page.$eval('.tc-plan-comparison a[aria-current=true] strong',
                n=>Number(n.textContent.replace(/\D/g,''))),await spend(),'Selected price includes the paid stack');
            await snapshot('itinerary');
            await follow('#tc-unlock');
            await see(check);
            assert.equal(await spend(),before);
            assert.ok(!new URL(page.url()).searchParams.has('purchases'));
            await follow('.tc-omit-stop');
            assert.ok(new URL(page.url()).searchParams.has('unavailable'));
            await snapshot('excluded');

            // An older data-center receipt already covers all three ore.
            // A region search must not buy them again, even from a cheaper shop.
            const {remote,datacenter}=await page.evaluate(async home=>{
                const {regions}=await (await fetch('/api/v1/world_data')).json();
                const dc=regions.flatMap(r=>r.datacenters).find(d=>d.worlds.some(w=>w.name===home));
                return {remote:dc.worlds.find(w=>w.name!==home).id,datacenter:dc.name};
            },world);
            const ore={...saved,world:remote,item:5111,id:'9007199254740993',quantity:3,price:389,hq:false};
            await page.evaluate(({world,ore})=>sessionStorage.setItem(
                'ultros.recipe.purchases.v1.43.'+world+'-datacenter.false.false',JSON.stringify([ore])
            ),{world,ore});
            await goto(path.replace('buy-scope=world','buy-scope=datacenter')+'&purchases=1');
            const paidOre='[data-listing="9007199254740993"][data-item="5111"] input:checked';
            await see(paidOre);
            await page.select('#tc-plan-options [name=buy-scope]','region');
            await follow('#tc-plan-options > button[type=submit]');
            await see(paidOre);
            assert.equal(query().get('buy-scope'),'region');
            assert.deepEqual(JSON.parse(quotes.at(-1).body).purchases,[ore]);
            assert.equal(await spend(),3*389);
            assert.equal(await page.$eval('#tc-paid-balance strong:last-child',n=>n.textContent),'0');
            assert.doesNotMatch(await share(),/purchases=|9007199254740993/);
            // A home-only search excludes new off-world listings. The paid
            // stack still counts, including after a scope change in Estimate.
            await page.select('#tc-plan-options [name=buy-scope]','world');
            await follow('#tc-plan-options > button[type=submit]');
            await see(paidOre);
            assert.equal(await spend(),3*389);
            await follow('#tc-plan-estimate');
            await page.select('#tc-estimate [name=market]',datacenter);
            await follow('#tc-estimate form > button');
            const resumed=await link('#tc-estimate-plan');
            assert.equal(resumed.searchParams.get('purchases'),'1');
            assert.equal(resumed.searchParams.get('world'),world);
            assert.equal(resumed.searchParams.get('buy-scope'),'datacenter');
            await follow('#tc-estimate-plan');
            await see(paidOre);
            assert.equal(await spend(),3*389);
            assert.deepEqual(JSON.parse(quotes.at(-1).body).purchases,[ore]);
            // Returning via a public quote must not upload the tab's receipt
            // until the player asks for it, even with no live ore listings.
            const prior=quotes.length;
            await follow('#tc-plan-public');
            await see('#tc-refresh-stops');
            assert.equal(quotes.length,prior);
            assert.ok(await spend()<=original,'The public quote can buy ore from the local shop');
            await follow('#tc-refresh-stops');
            await see(paidOre);
            assert.equal(await spend(),3*389);
            await goto(path+'&owned=5111%3A3&purchases=1');
            await see('#tc-purchase-message');
            assert.match(await page.$eval('#tc-purchase-message',n=>n.textContent),/0 of 1 saved/);
            assert.equal(await spend(),0);
            assert.equal(await page.$eval('#tc-paid-balance',n=>n.hidden),true);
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
