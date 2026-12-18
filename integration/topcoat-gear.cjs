const assert=require('node:assert/strict');
const {join}=require('node:path');

module.exports=async function gear(browser,base,world,artifacts){
    const ctx=await browser.createBrowserContext();
    const tab=await ctx.newPage();
    tab.setDefaultTimeout(30000);
    const errors=[],requests=[];
    tab.on('pageerror',e=>errors.push(e.message));
    tab.on('request',r=>requests.push(new URL(r.url()).pathname));
    const visit=async path=>{
        const r=await tab.goto(new URL(path,base).href,{waitUntil:'domcontentloaded',timeout:90000});
        assert.equal(r.status(),200,path);
        assert.equal(r.headers()['x-ultros-renderer'],'server',path);
    };
    const snap=async label=>{
        assert.ok(await tab.evaluate(()=>document.documentElement.scrollWidth<=innerWidth+1),label);
        await tab.screenshot({path:join(artifacts,'gear-'+label+'.png')});
    };
    let list;
    try{
        await tab.setCookie(...Object.entries({TOPCOAT:'1',HOME_WORLD:world,theme_mode:'dark',HIDE_ADS:'true',theme_palette:'ishgard'})
            .map(([name,value])=>({name,value,url:base.href})));
        const path='/items/jobset/SAM/set/770?market=Aether';
        await tab.setViewport({width:1440,height:930});
        await tab.setJavaScriptEnabled(false);
        await visit(path);
        const targets=await tab.$$eval('#tc-pieces tbody a[href^="/recipe/"]',els=>els.map(e=>Number(e.pathname.split('/').pop())));
        assert.ok(targets.length>1);
        assert.equal(await tab.$$eval('#tc-set-materials .tc-stats dd',els=>els.length),2);
        await snap('pieces');
        await tab.setJavaScriptEnabled(true);
        await visit(path);
        await tab.waitForSelector('#tc-set-owned',{visible:true});
        const chosen=await tab.$$eval('#tc-set-materials table:first-of-type tr[data-amount]',els=>els.map(row=>({
            id:row.cells[0].dataset.listItem,n:Number(row.dataset.amount),name:row.querySelector('a').textContent
        })));
        assert.ok(chosen.length>2);
        const first=chosen[0],second=chosen[1];
        assert.ok(second.n>1);
        await tab.evaluate(data=>localStorage.setItem('ultros.craft.on_hand.v1',JSON.stringify(data)),
            {[first.id]:first.n,[second.id]:1});
        const sums=await tab.$eval('#tc-set-materials .tc-stats',el=>el.innerText);
        await tab.click('#tc-set-owned');
        await tab.waitForSelector('#tc-set-materials tr[data-covered]');
        assert.equal(await tab.$eval('#tc-set-materials tr[data-covered] th',el=>el.dataset.listItem),first.id);
        assert.equal(await tab.$eval('#tc-set-materials th[data-list-item="'+second.id+'"]',el=>Number(el.dataset.listQuantity)),second.n-1);
        assert.ok(!requests.some(p=>p==='/market-beta/pricing'||p.startsWith('/market-beta/inventory/')),
            'gear deductions stay on the device');
        await tab.click('#tc-set-materials .tc-list-batch');
        await tab.waitForSelector('.tc-add-row input[type=number]',{visible:true});
        const added=await tab.$$eval('.tc-add-row',rows=>rows.map(row=>[row.querySelector('label span').textContent,row.querySelector('[type=number]').valueAsNumber]));
        assert.equal(added[0][0],second.name);
        assert.equal(added[0][1],second.n-1);
        assert.ok(!added.some(row=>row[0]===first.name));
        await tab.keyboard.press('Escape');
        await tab.setViewport({width:320,height:815});
        await tab.$eval('#tc-set-materials',e=>e.scrollIntoView({block:'start'}));
        await snap('mobile');
        assert.ok(await tab.$$eval('#tc-set-materials tbody th a',links=>links.length&&links.every(n=>n.parentElement.clientWidth>210&&n.getBoundingClientRect().height<72)),
            'Material names must not collapse into a narrow column');
        await tab.click('#tc-set-owned');
        await tab.waitForSelector('#tc-set-owned[aria-pressed=false]');
        assert.equal(await tab.$eval('#tc-set-materials .tc-stats',el=>el.textContent.replace(/\s/g,'')),sums.replace(/\s/g,''));
        // An edit in On hand should recompute the same bill. A subsequent
        // storage failure must not leave obsolete deductions in batch actions.
        await tab.click('#tc-set-owned');
        await tab.waitForSelector('#tc-set-owned[aria-pressed=true]');
        const setStock=raw=>tab.evaluate(value=>{
            localStorage.setItem('ultros.craft.on_hand.v1',value);
            window.dispatchEvent(new Event('ultros:stock'));
        },raw);
        await setStock(JSON.stringify({[second.id]:second.n}));
        await tab.waitForFunction(id=>document.querySelector('tr[data-covered] th')?.dataset.listItem===id,{},second.id);
        await setStock('invalid data');
        await tab.waitForSelector('#tc-set-owned[aria-pressed=false]');
        assert.match(await tab.$eval('#tc-gear-note',n=>n.textContent),/full quantities/);
        assert.equal(await tab.$('#tc-set-materials tr[data-covered]'),null);
        assert.ok(await tab.$$eval('#tc-set-materials tr[data-amount]',rows=>rows.every(r=>
            r.cells[0].dataset.listQuantity===r.dataset.amount)));
        await setStock('{}');
        if(process.env.TEST_AUTH==='1'){
            assert.ok(['127.0.0.1','localhost','[::1]'].includes(base.hostname));
            const key=Date.now();
            await visit('/test/login?user_id='+key+'&username=GearQA&redirect=/list');
            list=await tab.evaluate(async ({world,key})=>{
                const name='Gear set '+key;
                const data=await (await fetch('/api/v1/world_data')).json();
                const w=data.regions.flatMap(r=>r.datacenters.flatMap(d=>d.worlds)).find(w=>w.name===world);
                const r=await fetch('/api/v1/list/create',{method:'POST',headers:{'Content-Type':'application/json'},
                    body:JSON.stringify({name,wdr_filter:{World:w.id}})});
                if(!r.ok)throw Error('Unable to create list');
                return (await (await fetch('/api/v1/list')).json()).find(v=>v.list.name===name).list.id;
            },{world,key});
            await visit(path+'&save=1');
            await tab.select('#tc-set-save [name=list]',String(list));
            await Promise.all([tab.waitForNavigation({waitUntil:'domcontentloaded',timeout:80000}),tab.click('#tc-set-save button[type=submit]')]);
            assert.equal(new URL(tab.url()).pathname,'/list/'+list);
            assert.deepEqual(await tab.$$eval('.tc-goal',els=>els.map(el=>Number(el.id.split('-').pop())).sort()),targets.sort());
        }
        assert.deepEqual(errors,[]);
        assert.ok(!requests.some(p=>p.endsWith('.wasm')));
        console.log('Topcoat gear prices, local material deductions, batch quantities and project targets passed');
    }finally{
        if(list)await tab.evaluate(async id=>fetch('/api/v1/list/'+id+'/delete',{method:'DELETE'}),list).catch(()=>{});
        await ctx.close();
    }
};
