// This test uses two IDs that would round to the same JS Number. The
// offline test's proxy can lose a receipt after the DB commits the list.
const assert=require('node:assert/strict');
module.exports=async({tab,visit,origin,progress,visible,loseReceipt})=>{
    const first='811'+Date.now().toString().slice(-12)+'001';
    const second=first.slice(0,-1)+'2';
    assert.equal(Number(first),Number(second));
    const login=id=>visit('/test/login?user_id='+id+'&username=Crafter'+id+'&redirect=/list');
    const switchAccount=()=>tab.evaluate(async id=>{
        const response=await fetch('/test/login?user_id='+id+'&username=Other&redirect=/list');
        if(!response.ok)throw Error('Login failed');
    },second);
    const posted=[];
    tab.on('request',request=>{
        const url=new URL(request.url());
        if(url.origin===origin&&url.pathname==='/api/v1/list/online'){
            const payload=request.postData();
            posted.push({owner:payload.match(/"expected_owner":(\d+)/)?.[1],revision:JSON.parse(payload).source_revision});
        }
    });
    const guard=async()=>{
        await tab.click('.dl-options > summary');
        await tab.click('#dl-connect summary');
        await visible('#dl-sync button:enabled');
        await tab.waitForFunction(()=>!!document.querySelector('#dl-sync select').value);
    };
    await login(first);
    await visit('/recipe/192?world=Gilgamesh&save=1&craft=5057%3A43&quantity=3&shards-exclude=true&include-vendors=true');
    await visible('#tc-device-save button');
    await Promise.all([tab.waitForNavigation({waitUntil:'domcontentloaded'}),tab.click('#tc-device-save button')]);
    await progress('0 / 18');
    const path=new URL(tab.url()).pathname;
    const id=decodeURIComponent(path.split('/').pop());
    const saved=()=>tab.evaluate(async id=>{
        const storage=await import('/static/guest-list-store.mjs');
        const {revision,online}=await storage.guestLoad(id);
        return {revision,online};
    },id);
    await guard();
    assert.match(await tab.$eval('#dl-connect [role=status]',n=>n.textContent),new RegExp(first));
    await switchAccount();
    await tab.click('#dl-sync button');
    await tab.waitForFunction(()=>document.querySelector('#dl-sync')?.hidden);
    assert.ok(!(await saved()).online,'A changed account cannot bind the device');
    await login(first);
    await visit(path);
    await progress('0 / 18');
    await guard();
    await tab.evaluate(async id=>{
        const s=await import('/static/guest-list-store.mjs');
        const record=await s.guestLoad(id);
        await s.guestSave(id,record.revision,record.name,record.snapshot,true);
    },id);
    await tab.click('#dl-sync button');
    await visible('#dl-status button');
    assert.ok(!(await saved()).online,'A stale tab cannot bind a newer revision');
    assert.deepEqual(posted,[]);
    await visit(path+'?make_online=1');
    await progress('0 / 18');
    await visible('#dl-sync button:enabled');
    await tab.waitForFunction(()=>!!document.querySelector('#dl-sync select').value);
    const {revision}=await saved();
    loseReceipt();
    await tab.click('#dl-sync button');
    await visible('#dl-resume');
    assert.equal((await saved()).online.acknowledged,0);
    const name=await tab.$eval('#tc-device h1',h=>h.textContent);
    await switchAccount();
    await tab.click('#tc-device .tc-controls button:not(#dl-resume)');
    await visible('#tc-device a[href^="/login"]');
    assert.notEqual(await tab.$eval('#tc-device h1',h=>h.textContent),name);
    assert.equal(await tab.$('#tc-device button,#tc-device a[href*="full=1"]'),null);
    assert.equal((await saved()).online.owner,first);
    await visit('/list');
    await visible('#tc-devices a[href*="device%3A"]'); // independent project
    assert.equal(await tab.$('#tc-devices a[href="'+path+'"]'),null);
    await login(first);
    await visible('#tc-devices a[href="'+path+'"]');
    assert.match(await tab.$eval('#tc-devices',node=>node.textContent),/Finish sync/);
    await visit(path);
    await visible('#dl-resume');
    await Promise.all([tab.waitForNavigation({waitUntil:'domcontentloaded'}),tab.click('#dl-resume')]);
    const {online}=await saved();
    assert.equal(online.owner,first);
    assert.equal(online.acknowledged,revision);
    assert.equal(new URL(tab.url()).pathname,'/list/'+online.list_id);
    assert.ok(await tab.$('#tc-shopping'));
    assert.match(await tab.$eval('#tc-shopping > .tc-dim',p=>p.textContent),/recipe materials/);
    assert.ok(await tab.$('#tc-shopping a[href*="tc-project-options"]'),'Vendor setting stays enabled');
    // A cheaper board is also valid. The NPC shop caps the estimate for 18 ore.
    const cost=await tab.$eval('#tc-shopping .tc-cart strong .tc-gil',el=>Number(el.textContent.replace(/,/g,'')));
    assert.ok(cost>0&&cost<=18*18,'Price the project with NPC fallback');
    assert.deepEqual(posted,[1,2].map(()=>({owner:first,revision:String(revision)})));
    const accounts=await tab.evaluate(async()=> (await (await fetch('/api/v1/list')).json()).map(row=>row.list.id));
    assert.deepEqual(accounts,[online.list_id],'An interrupted receipt never creates two account copies');
    await visible('#tc-copy-start');
    await tab.click('#tc-copy-start');
    assert.match(await tab.$eval('#tc-copy',el=>el.textContent),/Recipe materials become shopping rows/);
    await Promise.all([tab.waitForNavigation({waitUntil:'domcontentloaded'}),tab.click('#tc-copy [data-create]')]);
    await progress('0 / 18');
    assert.notEqual(new URL(tab.url()).pathname,path,'Taking a copy must create a separate list');
    assert.ok(await tab.$('#dl-project[hidden]'),'The copy is a shopping list without a second crafting plan');
    await visit(path);
    await tab.waitForFunction(id=>location.pathname==='/list/'+id,{},online.list_id);
    await tab.evaluate(async list=>{
        const r=await fetch('/api/v1/list/'+list+'/delete',{method:'DELETE'});
        if(!r.ok)throw Error('Could not remove the QA list');
    },online.list_id);
    console.log('Device account switch, stale consent, receipt recovery and idempotent sync passed');
};
