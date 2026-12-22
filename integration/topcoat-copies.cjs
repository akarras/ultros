'use strict';
// Start from an actual server snapshot, then fork it in the browser. Don't
// start the classic editor on fallback as that would sync the test edit.
const assert=require('node:assert/strict');

module.exports=async function copies(browser,base,world){
    assert.ok(['127.0.0.1','localhost','[::1]'].includes(base.hostname));
    const context=await browser.createBrowserContext();
    const tab=await context.newPage();
    const errors=[],batches=[],workers=[],fallbacks=[];
    let id;
    const user=Date.now();
    const go=path=>tab.goto(new URL(path,base).href,{waitUntil:'domcontentloaded',timeout:90000});
    const api=(path,method='GET',body)=>tab.evaluate(async(path,method,body)=>{
        const r=await fetch('/api/v1/'+path,{method,headers:{'Content-Type':'application/json'},body:JSON.stringify(body)});
        if(!r.ok)throw Error(path+' HTTP '+r.status);
        const text=await r.text();
        return text?JSON.parse(text):null;
    },path,method,body);
    try{
        tab.setDefaultTimeout(30000);
        tab.on('pageerror',err=>errors.push(err.message));
        await tab.setRequestInterception(true);
        tab.on('request',request=>{
            const url=new URL(request.url());
            if(url.origin!==base.origin && !['data:','blob:'].includes(url.protocol))return request.abort();
            if(url.pathname==='/market-beta/list/versions')batches.push(JSON.parse(request.postData()));
            if(request.isNavigationRequest() && url.searchParams.has('full')){
                fallbacks.push(url.pathname);
                return request.respond({status:200,contentType:'text/html',body:'<title>Recovery</title>'});
            }
            return request.continue();
        });
        tab.on('workercreated',w=>{if(w.url().includes('workspace-copies.js'))workers.push(w.url());});
        await tab.setViewport({width:1440,height:950});
        await tab.setCookie(...Object.entries({TOPCOAT:'1',HOME_WORLD:world,HIDE_ADS:'true'})
            .map(([name,value])=>({name,value,url:base.href})));
        await go('/test/login?user_id='+user+'&username=Saved'+user+'&redirect=/list');
        const home=(await api('world_data')).regions.flatMap(r=>r.datacenters.flatMap(dc=>dc.worlds)).find(w=>w.name===world);
        await api('list/create','POST',{name:'Saved online',wdr_filter:{World:home.id}});
        id=(await api('list'))[0].list.id;
        const path='/list/'+id;
        const add=item=>api('list/'+id+'/add/item','POST',{list_id:id,id:0,item_id:item,quantity:3,hq:null,acquired:0});
        const live=async()=>{
            await go(path);
            await tab.waitForSelector('.tc-list-live .tc-online');
            assert.ok(await tab.$('.tc-edit-row:not([hidden])'));
        };
        await add(5057);
        await live();
        assert.equal(workers.length,0);
        assert.ok(!await tab.evaluate(()=>performance.getEntriesByType('resource').some(r=>r.name.includes('workspace-copies'))));
        const key='ultros.listdoc.v1.'+user+'.'+id;
        const paused='ultros.listdoc.write-paused.v1.'+user+'.'+id;
        await tab.evaluate(({id,key})=>new Promise((resolve,reject)=>{
            const url=new URL('/api/v1/realtime/events',location.href);
            url.protocol='ws:';
            const ws=new WebSocket(url);
            const timer=setTimeout(()=>{ws.close();reject(Error('Missing document'));},15000);
            ws.onopen=()=>ws.send(JSON.stringify({SubscribeListDoc:{subscription_id:1,list_id:id,version:''}}));
            ws.onmessage=e=>{
                const data=JSON.parse(e.data).ListDocSubscribed;
                if(!data?.payload?.Snapshot)return;
                clearTimeout(timer);
                localStorage.setItem(key,data.payload.Snapshot);
                ws.close();
                resolve();
            };
        }),{id,key});
        const copy=()=>tab.evaluate(key=>localStorage.getItem(key),key);
        const saved=await copy();
        assert.ok(saved.length>20);
        await live();
        assert.equal(workers.length,1);
        await live();
        assert.equal(workers.length,1,'repeated visit can skip loading the codec');
        assert.deepEqual(batches,[],'direct list page already had the version');
        await add(5111);
        await live();
        assert.ok(await tab.$('.tc-progress[data-item="5111"]'));
        assert.equal(workers.length,2,'new server version needs a fresh check');
        assert.equal(await copy(),saved,'checking an older cache never replaces it');
        await go('/items?world='+world);
        await tab.waitForSelector('#tc-explorer .tc-list-pick');
        await tab.click('#tc-explorer .tc-list-pick');
        await tab.waitForSelector('#tc-add-form button:enabled',{visible:true});
        assert.equal(await tab.$eval('#tc-add-form [name=destination]',s=>s.value),String(id));
        assert.deepEqual(batches,[[id]]);
        assert.equal(workers.length,2);
        await tab.keyboard.press('Escape');
        const wrong=await tab.evaluate(async id=>(await fetch('/market-beta/list/versions',{
            method:'POST',headers:{'Content-Type':'application/json','X-Ultros-Viewer':'441'},
            body:JSON.stringify([id])
        })).status,id);
        assert.equal(wrong,409);
        const fallback=async()=>{
            const count=fallbacks.length;
            await go(path);
            await tab.waitForFunction(()=>document.title==='Recovery');
            assert.deepEqual(fallbacks.slice(count),[path]);
        };
        await tab.evaluate(key=>localStorage.setItem(key,'1'),paused);
        await fallback();
        assert.equal(workers.length,2,'paused copies bypass the codec');
        await tab.evaluate(key=>localStorage.removeItem(key),paused);
        await live();
        await tab.evaluate(async key=>{
            const bundle=new URL(document.querySelector('.tc-tools').dataset.device,location.href);
            const {default:init,DeviceList}=await import(new URL('./device_lists.js',bundle).href);
            await init();
            const doc=DeviceList.open(Uint8Array.from(atob(localStorage.getItem(key)),c=>c.charCodeAt(0)));
            try{
                doc.change(JSON.stringify({action:'rename',name:'Private offline edit'}));
                localStorage.setItem(key,btoa(String.fromCharCode(...doc.snapshot())));
            }finally{doc.free();}
        },key);
        const pending=await copy();
        assert.ok(pending!==saved);
        await fallback();
        assert.equal(workers.length,3,'changed local bytes invalidate a previous receipt');
        assert.equal(await copy(),pending);
        assert.equal((await api('list'))[0].list.name,'Saved online');
        await tab.evaluate(key=>localStorage.setItem(key,'invalid snapshot'),key);
        await fallback();
        assert.equal(await copy(),'invalid snapshot');
        assert.deepEqual(errors,[]);
        console.log('Synced, older, offline, paused and malformed classic copies passed');
    }catch(error){
        console.error('Saved copies',tab.url(),{workers:workers.length,batches,fallbacks,errors});
        throw error;
    }finally{
        if(id)await api('list/'+id+'/delete','DELETE').catch(()=>{});
        await context.close();
    }
};
