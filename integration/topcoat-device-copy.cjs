'use strict';
// The proxy cuts off the origin for the service worker as well as the page.
const assert=require('node:assert/strict');
module.exports=async({tab,visit,visible,shot,progress,world,requests,disconnect})=>{
    const user='812'+Date.now().toString().slice(-12)+'012';
    await visit('/test/login?user_id='+user+'&username=OfflineShopper&redirect=/list');
    const api=(path,method='GET',body)=>tab.evaluate(async(path,method,body)=>{
        const r=await fetch('/api/v1/'+path,{method,headers:{'Content-Type':'application/json'},body:JSON.stringify(body)});
        if(!r.ok)throw Error(path+' HTTP '+r.status);
        const raw=await r.text();
        return raw?JSON.parse(raw):null;
    },path,method,body);
    const home=(await api('world_data')).regions.flatMap(r=>r.datacenters.flatMap(d=>d.worlds)).find(w=>w.name===world);
    const name='Offline <workshop> '+user.slice(-8);
    await api('list/create','POST',{name,wdr_filter:{World:home.id}});
    const id=(await api('list')).find(row=>row.list.name===name).list.id;
    const endpoint='list/'+id, start='#tc-copy-start', confirm='#tc-copy [data-create]';
    const open=async()=>{
        await visible(start);
        await tab.click(start);
        await visible(confirm);
    };
    try{
        const items=Array.from({length:52},(_,i)=>({
            id:0,list_id:id,item_id:5056+i,hq:i===1?true:null,quantity:3,
            acquired:i===0?3:i===1?1:0,target_price:i===0?0:i===1?988:null
        }));
        await api(endpoint+'/add/items','POST',items);
        const [entry,before]=await api(endpoint);
        assert.equal(entry.permission,'Owner');
        assert.equal(before.length,items.length);
        assert.equal(before.find(row=>row.item_id===5056).target_price,0);
        const acquired=before.reduce((n,r)=>n+(r.acquired||0),0);
        assert.equal(acquired,4);
        const first=requests.length;
        await visit('/'+endpoint+'?remaining=1');
        assert.equal(await tab.$$('form.tc-progress').then(rows=>rows.length),50);
        const totals=()=>tab.$eval('#tc-shopping .tc-cart',n=>n.textContent);
        const all=await totals();
        const submit=async selector=>Promise.all([tab.waitForNavigation({waitUntil:'domcontentloaded'}),tab.click(selector)]);
        await tab.type('#tc-shop-find input[type=search]','IrOn InGoT');
        await submit('#tc-shop-find button');
        assert.equal(new URL(tab.url()).searchParams.get('remaining'),'1');
        assert.equal(await tab.$$eval('.tc-shopping-items tbody tr',rows=>rows.length),1);
        assert.equal(await tab.$eval('form.tc-progress',n=>n.dataset.item),'5057');
        assert.equal(await totals(),all);
        await submit('.tc-shop-filter a');
        assert.equal(await tab.$$('form.tc-progress').then(rows=>rows.length),50);
        // A completed item is reachable by ID without Still needed.
        await visit('/'+endpoint+'?remaining=1&find=5056');
        assert.match(await tab.$eval('.tc-shop-filter',n=>n.textContent),/No matching items/);
        await submit('#tc-shopping .tc-shopping-bar nav a:first-child');
        assert.equal(await tab.$eval('.tc-shopping-items tr[id] form.tc-progress',n=>n.dataset.item),'5056');
        assert.equal(await totals(),all);
        // Copy while only the single filtered item is visible.
        await open();
        await shot('device-copy');
        await tab.keyboard.press('Escape');
        await tab.waitForFunction(()=>document.activeElement===document.querySelector('#tc-copy-start'));
        assert.ok(!requests.slice(first).some(path=>path.endsWith('.wasm') || path.includes('/device/')));
        const input='form.tc-progress input';
        await tab.$eval(input,input=>{input.value='2';input.dispatchEvent(new Event('input',{bubbles:true}));});
        await open();
        await tab.click(confirm);
        await tab.waitForFunction(()=>document.querySelector('#tc-copy [role=status]').textContent.includes('pending counts'));
        await tab.keyboard.press('Escape');
        await tab.$eval(input,input=>{input.value=input.defaultValue;input.dispatchEvent(new Event('input',{bubbles:true}));});
        await open();
        await Promise.all([tab.waitForNavigation({waitUntil:'domcontentloaded'}),tab.click(confirm)]);
        const path=new URL(tab.url()).pathname;
        assert.match(path,/^\/list\/device\/device%3A/i);
        await progress('4 / 156');
        assert.equal(await tab.$eval('#tc-device h1',h=>h.textContent),'Copy of '+name);
        const link='a.tc-target-chart[data-item="5057"][data-goal="988"][data-quality="hq"]';
        await tab.waitForFunction((selector,world)=>document.querySelector(selector)?.pathname==='/item/'+world+'/5057',{},link,world);
        await tab.waitForFunction(()=>document.querySelector('#tc-offline-state')?.textContent==='Available offline'
            && !!navigator.serviceWorker.controller && document.querySelector('a[href="/item/5057?quality=hq"]')?.textContent.includes('Iron Ingot'));
        disconnect(true);
        const response=await visit(path);
        assert.ok(response.fromServiceWorker());
        await visible('#tc-device[data-offline-editor] .dl-quantity');
        assert.equal(await tab.$$eval('#tc-device tbody tr',rows=>rows.length),52);
        const zero='tr:has(a[href="/item/5056"])';
        assert.equal(await tab.$eval(zero+' [data-column="Target"]',cell=>cell.textContent),'0');
        await tab.click(zero+' .dl-edit');
        assert.equal(await tab.$eval('#dl-change [name=target_price]',input=>input.value==='0' && input.checkValidity()),true);
        await tab.keyboard.press('Escape');
        assert.match(await tab.$eval('a[href="/item/5057?quality=hq"]',a=>a.closest('tr').textContent),/988/);
        await tab.click('tr:has(a[href="/item/5057?quality=hq"]) .dl-quantity button:last-child');
        await progress('5 / 156');
        await visit(path);
        await progress('5 / 156');
        disconnect(false);
        await visit('/'+endpoint);
        assert.deepEqual((await api(endpoint))[1],before,'Local edits must not touch the account copy');
        assert.equal((await api('list')).length,1,'No additional account list');
        console.log('Device copy includes filtered and paged rows, preserves HQ and targets, reopens offline and stays independent');
    } finally {
        disconnect(false);
        await api(endpoint+'/delete','DELETE');
    }
};
