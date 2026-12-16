'use strict';
const assert=require('node:assert/strict');

module.exports=async function imports(browser,base,world,artifacts){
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

    const names=[];
    page.on('request',r=>{
        if(r.url().endsWith('/market-beta/list/matches'))names.push(JSON.parse(r.postData()));
    });
    const center=selector=>page.$eval(selector,el=>el.scrollIntoView({block:'center',behavior:'instant'}));
    const preview=async value=>{
        await page.waitForSelector('#tc-import textarea',{visible:true});
        await page.$eval('#tc-import textarea',(n,v)=>{n.value=v;},value);
        await page.click('#tc-import [data-source] button');
    };
    const example='Furniture\n=============\nEastern Indoor Pond: 2\nDyes\nRuby Red: 7\nRuby Red Dye: 1\nFurniture (With Dye)\nEastern Indoor Pond (Ruby Red): 2';
    const save='#tc-import [data-preview] button[type=submit]';
    const review=async trigger=>{
        await page.waitForSelector(trigger,{visible:true});
        await center(trigger);
        await page.click(trigger);
        await preview(example);
        await page.waitForSelector(save,{visible:true});
        assert.deepEqual(names.at(-1),['Eastern Indoor Pond','Ruby Red','Ruby Red Dye']);
        assert.deepEqual(await page.$$eval('#tc-import input[type=number]',a=>a.map(n=>n.value)),['2','8']);
        assert.ok(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth+1));
    };
    try{
        page.setDefaultTimeout(18000);
        page.on('pageerror',error=>errors.push(error.message));
        await page.setCookie(...Object.entries({TOPCOAT:'1',theme_mode:'dark',HOME_WORLD:world,HIDE_ADS:'true'})
            .map(([name,value])=>({name,value,url:base.href})));
        await visit('/test/login?user_id='+user+'&username=Import'+user+'&redirect=/list');
        const home=(await api('world_data')).regions.flatMap(r=>r.datacenters.flatMap(dc=>dc.worlds)).find(w=>w.name===world);
        await api('list/create','POST',{name:'Furniture',wdr_filter:{World:home.id}});
        id=(await api('list'))[0].list.id;
        await page.setViewport({width:320,height:760,isMobile:true,hasTouch:true});
        await visit('/list/'+id);
        const start='#tc-import-start';
        await page.waitForSelector(start,{visible:true});
        await center(start);
        await page.click(start);
        await preview('Iron Ingot: -3');
        await page.waitForFunction(()=>document.querySelector('#tc-import output').textContent.includes('line 1'));
        assert.equal(names.length,0);
        await preview('<img src=x>: 3\nIron Ingot: 2');
        await page.waitForFunction(()=>document.querySelector('#tc-import output').textContent.includes('Check these names'));
        assert.equal(await page.$('#tc-import img'),null);
        assert.deepEqual(await rows(),[]);
        await page.keyboard.press('Escape');
        await page.waitForSelector('#tc-import',{hidden:true});
        await review(start);
        await page.screenshot({path:artifacts+'/import-mobile.png'});
        await page.click('#tc-import input[type=checkbox]');
        await page.$eval('#tc-import [aria-label="Quantity of Ruby Red Dye"]',n=>{n.value='6';});
        await Promise.all([page.waitForNavigation({waitUntil:'domcontentloaded'}),page.click(save)]);
        assert.deepEqual((await rows()).map(r=>[r.item_id,r.quantity]),[[30116,6]]);
        if(process.env.TEST_DEVICE==='1'){
            await page.setViewport({width:1150,height:820});
            await visit('/list');
            await page.waitForSelector('#tc-create-device input[name=title]',{visible:true});
            await page.type('#tc-create-device input[name=title]','Apartment');
            await Promise.all([page.waitForNavigation({waitUntil:'domcontentloaded'}),page.click('#tc-create-device button')]);
            await review('#dl-import');
            await page.click(save);
            await page.waitForFunction(()=>document.querySelectorAll('#dl-table tbody tr').length===2);
            assert.match(await page.$eval('#dl-table',n=>n.textContent),/Eastern Indoor Pond/);
            await page.click('#dl-undo');
            await page.waitForFunction(()=>!document.querySelector('#dl-table tbody tr'));
            await page.click('#dl-redo');
            await page.waitForFunction(()=>document.querySelectorAll('#dl-table tbody tr').length===2);
            assert.equal((await rows()).length,1);
        }
        assert.deepEqual(errors,[]);
        console.log('MakePlace preview, text validation, quantity editing and selected additions passed');
    }catch(error){
        console.error('Import',page.url(),errors,await page.evaluate(()=>document.querySelector('#tc-import output')?.textContent||
            document.querySelector('#dl-status')?.textContent?.slice(0,150)).catch(()=>null));
        throw error;
    }finally{
        if(id)await api('list/'+id+'/delete','DELETE').catch(()=>{});
        await context.close();
    }
};
