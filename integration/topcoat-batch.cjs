'use strict';
const assert=require('node:assert/strict');
const activate=require('./topcoat-activate.cjs');

module.exports=async function batch(browser,base,world,artifacts){
    const context=await browser.createBrowserContext();
    const page=await context.newPage();
    const errors=[];
    const user=Date.now();
    let id;
    const visit=async path=>{
        const r=await page.goto(new URL(path,base).href,{waitUntil:'domcontentloaded',timeout:90000});
        assert.equal(r.headers()['x-ultros-renderer'],'server');
    };
    const api=(path,method='GET',body)=>page.evaluate(async(path,method,body)=>{
        const r=await fetch('/api/v1/'+path,{method,headers:{'Content-Type':'application/json'},body:JSON.stringify(body)});
        if(!r.ok)throw Error(path+' HTTP '+r.status);
        const text=await r.text();
        return text?JSON.parse(text):null;
    },path,method,body);
    const rows=async()=> (await api('list/'+id))[1];
    const pick=async (action,all=true)=>{
        await activate(page,'#tc-select-rows');
        await page.waitForSelector('#tc-multi:not([hidden])');
        await activate(page,all?'#tc-select-page':'.tc-line-check input');
        await page.select('#tc-multi [name=operation]',action);
        await activate(page,'#tc-multi-review');
        await page.waitForSelector('#tc-multi-confirm[open]');
    };
    const confirm=async status=>{
        await Promise.all([
            page.waitForNavigation({waitUntil:'domcontentloaded'}),
            page.click('#tc-multi-confirm button[type=submit]')
        ]);
        assert.equal(new URL(page.url()).searchParams.get('status'),status);
    };
    try{
        page.setDefaultTimeout(24000);
        page.on('pageerror',e=>errors.push(e.message));
        await page.setCookie(...Object.entries({TOPCOAT:'1',theme_mode:'dark',HOME_WORLD:world,HIDE_ADS:'true'})
            .map(([name,value])=>({name,value,url:base.href})));
        await visit('/test/login?user_id='+user+'&username=Batch'+user+'&redirect=/list');
        const home=(await api('world_data')).regions.flatMap(r=>r.datacenters.flatMap(dc=>dc.worlds)).find(w=>w.name===world);
        await api('list/create','POST',{name:'Craft shop',wdr_filter:{World:home.id}});
        id=(await api('list'))[0].list.id;
        const add=(item_id,hq,quantity)=>api('list/'+id+'/add/item','POST',{list_id:id,id:0,item_id,hq,quantity,acquired:0});
        await add(5057,null,7);
        await add(5057,true,2);
        for(const width of [390,320]){
            await page.setViewport({width,height:844,isMobile:true,hasTouch:true});
            await visit('/list/'+id);
            await page.waitForSelector('.tc-list-live .tc-online');
            await page.waitForSelector('#tc-copy-start',{visible:true});
            await page.evaluate(()=>document.fonts.ready);
            const layout=await page.evaluate(()=>{
                const bottom=selector=>document.querySelector(selector).getBoundingClientRect().bottom;
                return {
                    bar:document.querySelector('.mobile-bar').getBoundingClientRect().top,
                    header:bottom('.tc-shopping-items tbody th'),
                    save:bottom('.tc-progress .tc-count-shortcut'),
                    overflow:document.documentElement.scrollWidth-innerWidth
                };
            });
            assert.ok(layout.overflow<=1 && layout.header<=layout.bar,JSON.stringify(layout));
            if(width===390)assert.ok(layout.save<=layout.bar,'First count above phone navigation '+JSON.stringify(layout));
            await page.tap('.tc-to-items');
            await page.waitForFunction(()=>location.hash==='#tc-shopping-rows' && document.activeElement.id==='tc-shopping-rows');
            await page.keyboard.press('Tab');
            assert.ok(await page.$eval('.tc-shopping-items tbody th a',item=>item===document.activeElement));
            assert.ok(await page.$eval('.tc-progress .tc-count-shortcut',button=>{
                const r=button.getBoundingClientRect();
                return button.contains(document.elementFromPoint(r.x+r.width/2,r.y+r.height/2));
            }),'The jump exposes the first row’s controls');
        }
        await page.setViewport({width:360,height:840,isMobile:true,hasTouch:true});
        await visit('/list/'+id+'?q=Iron&find=Iron&sort=name-desc');
        await page.waitForSelector('.tc-list-pick');
        assert.ok(await page.evaluate(()=>{
            const ids=[...document.querySelectorAll('[id]')].map(n=>n.id).filter(id=>id.startsWith('tc-'));
            return new Set(ids).size===ids.length;
        }));
        await pick('done');
        assert.equal((await page.$$('#tc-multi-confirm li')).length,2);
        assert.equal(await page.$eval('#tc-multi output',o=>o.value),'2 selected');
        assert.match(await page.$eval('#tc-multi-confirm p',p=>p.textContent),/Extra purchases/);
        assert.ok(await page.$eval('#tc-multi',form=>{
            const operation = form.elements.operation;
            const submitter = form.querySelector('button[type=submit]');
            const event = new SubmitEvent('submit',{submitter,cancelable:true});
            operation.value = 'remove';
            form.dispatchEvent(event);
            operation.value = 'done';
            return event.defaultPrevented && !submitter.disabled;
        }), 'Changing a reviewed operation must require another review');
        assert.ok(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth+1));
        await page.screenshot({path:artifacts+'/batch-mobile.png'});
        await page.click('#tc-multi-back');
        await activate(page,'#tc-multi-cancel');
        assert.ok((await rows()).every(row=>!row.acquired));
        assert.ok(await page.$eval('#tc-select-rows',b=>document.activeElement===b && b.getAttribute('aria-expanded')==='false'));
        assert.equal(await page.$('.tc-line-check input:checked'),null);
        await pick('done');
        await confirm('saved');
        assert.equal(new URL(page.url()).searchParams.get('q'),'Iron');
        assert.equal(new URL(page.url()).searchParams.get('find'),'Iron');
        assert.equal(new URL(page.url()).searchParams.get('sort'),'name-desc');
        assert.ok((await rows()).every(row=>row.acquired===row.quantity));
        await pick('clear',false);
        assert.equal((await page.$$('#tc-multi-confirm li')).length,1);
        assert.ok(await page.$eval('#tc-select-page',input=>input.indeterminate && !input.checked));
        await confirm('saved');
        assert.equal((await rows()).filter(row=>!row.acquired).length,1);
        await page.setViewport({width:1360,height:880});
        await pick('hq');
        await confirm('saved');
        const merged=await rows();
        assert.equal(merged.length,1);
        assert.equal(merged[0].hq,true);
        assert.equal(merged[0].quantity,9);
        await pick('remove');
        await add(5111,null,3);
        await confirm('changed');
        assert.equal((await rows()).length,2,'stale removal rejected');
        await pick('remove');
        await confirm('saved');
        assert.deepEqual(await rows(),[]);
        assert.deepEqual(errors,[]);
        console.log('Batch selection, review, quality merge, project version and stale delete checks passed');
    }catch(error){
        console.error('Batch failed',page.url(),errors,await page.evaluate(()=>[
            document.querySelector('#tc-multi')?.innerText?.slice(0,171),
            document.querySelector('#tc-shopping')?.innerText?.slice(0,174)
        ]).catch(()=>null));
        throw error;
    }finally{
        if(id)await api('list/'+id+'/delete','DELETE').catch(()=>{});
        await context.close();
    }
};
