// Same isolated origin and service worker as the manual-list scenario.
const assert=require('node:assert/strict');

module.exports=async({tab,world,visit,visible,progress,tools,shot,origin,requests,disconnect})=>{
    const posts=[];
    tab.on('request',req=>{
        const url=new URL(req.url());
        if(url.origin===origin&&/^\/market-beta\/device-(recipes|stacks)$/.test(url.pathname)){
            posts.push([url.pathname.split('-').pop(),JSON.parse(req.postData())]);
        }
    });
    const submit=async selector=>Promise.all([
        tab.waitForNavigation({waitUntil:'domcontentloaded',timeout:60000}),tab.click(selector)
    ]);
    const text=selector=>tab.$eval(selector,node=>node.textContent);
    const untilSaved=async()=>tab.waitForFunction(()=>document.querySelector('#dl-feedback')?.textContent.includes('Saved')&&
        !document.querySelector('#tc-device[aria-busy]'));
    const step='[data-step=item-5057]';
    const source=step+' select';
    const path='/recipe/192?world='+encodeURIComponent(world)+'&save=1&craft=5057%3A43&quantity=3&shards-exclude=true&include-vendors=true';
    requests.length=0;
    await visit(path);
    await visible('#tc-device-save button');
    assert.deepEqual(requests.filter(p=>/\.wasm$|\.rkyv$|\/device\//.test(p)),[]);
    await submit('#tc-device-save button');
    const listURL=new URL(tab.url()).pathname;
    assert.match(listURL,/^\/list\/device\/device%3A/i);
    await visible(step);
    await progress('0 / 18');
    assert.deepEqual(posts,[['recipes',{recipes:[192,43]}]]);
    assert.match(await text('#dl-table tbody'),/Iron Ore/);
    assert.equal(await tab.$eval(source,s=>s.value),'43');
    await shot('device-project');
    await tools();
    await tab.waitForSelector('#dl-price button:enabled');
    await tab.click('#dl-price button');
    await tab.waitForFunction(()=>document.querySelector('#dl-price-note')?.textContent.includes('NPC shops included'));
    await tab.click('#dl-project .dl-project-summary button');
    await visible('.dl-recommendation');
    assert.ok(posts.some(([type])=>type==='stacks'));
    for(const [type,payload] of posts){
        assert.deepEqual(Object.keys(payload).sort(),type==='recipes'?['recipes']:['ids','market']);
    }
    await tab.$eval(step+' [name=stock]',input=>input.value='1');
    await tab.click(step+' button[type=submit]');
    await progress('0 / 15');
    assert.equal(await tab.$('.dl-recommendation'),null);
    await tab.click('.dl-quantity button:last-child');
    await progress('1 / 15');
    await tab.click('#dl-undo');
    await progress('0 / 15');
    await tab.click('#dl-redo');
    await progress('1 / 15');
    await tab.waitForFunction(()=>document.querySelector('#tc-offline-state')?.textContent==='Available offline'&&
        !!navigator.serviceWorker.controller);
    disconnect(true);
    const sent=posts.length;
    const offline=await visit(listURL);
    assert.ok(offline.fromServiceWorker());
    await visible('#tc-device[data-offline-editor] '+step);
    await progress('1 / 15');
    assert.equal(await tab.$('#dl-project img, .dl-project-summary button'),null);
    await tab.click('#dl-done');
    await progress('15 / 15');
    await tab.$eval(step+' [name=done]',input=>input.value='2');
    await tab.click(step+' button[type=submit]');
    await tab.waitForFunction(()=>document.querySelector('[data-step=item-5057] [name=done]')?.value==='2');
    await untilSaved();
    await shot('device-project-offline');
    await visit(listURL);
    await visible(step);
    assert.equal(await tab.$eval(step+' [name=done]',input=>input.value),'2');
    await tab.click('#dl-reset');
    await progress('0 / 15');
    assert.equal(await tab.$eval(step+' [name=done]',input=>input.value),'0');
    await tab.click('#dl-undo');
    await untilSaved();
    assert.equal(await tab.$eval(step+' [name=done]',input=>input.value),'2');
    assert.equal(posts.length,sent);
    // Evict public catalog data independently. A missing recipe must
    // leave every target and its saved progress recoverable.
    await tab.evaluate(async()=>{
        const db=await new Promise((resolve,reject)=>{
            const open=indexedDB.open('ultros.device.recipes.v1');
            open.onsuccess=()=>resolve(open.result);
            open.onerror=()=>reject(open.error);
        });
        await new Promise((resolve,reject)=>{
            const tx=db.transaction('recipes','readwrite');
            tx.objectStore('recipes').clear();
            tx.oncomplete=resolve;
            tx.onabort=tx.onerror=()=>reject(tx.error);
        });
        db.close();
    });
    await visit(listURL);
    await visible('#dl-project .tc-note');
    assert.match(await text('#dl-project'),/Reconnect.*Recipe #192/);
    assert.equal(posts.length,sent);
    disconnect(false);
    await visit(listURL);
    await visible(step);
    assert.equal(await tab.$eval(step+' [name=done]',input=>input.value),'2');
    await tab.click('#dl-reset');
    await progress('0 / 15');
    await tools();
    await tab.select('#dl-search select','craft');
    await tab.type('#dl-search input','5057');
    await tab.click('#dl-search button');
    await visible('#dl-results button[aria-label^="Find recipes"]');
    await tab.click('#dl-results button[aria-label^="Find recipes"]');
    await visible('#dl-results [data-recipe="43"]');
    await tab.click('#dl-results [data-recipe="43"]');
    await visible('[data-step=target-43]');
    assert.equal(await tab.$$eval('[data-step^=target-]',els=>els.length),2);
    await tab.click('#dl-undo');
    await tab.waitForSelector('[data-step=target-43]',{hidden:true});
    await visit(path);
    await visible('#tc-device-save button');
    await tab.select('#tc-device-save select',decodeURIComponent(listURL.split('/').pop()));
    await submit('#tc-device-save button');
    assert.equal(new URL(tab.url()).pathname,listURL);
    await visible(step);
    assert.equal(await tab.$eval('[data-step=target-192] [name=count]',input=>input.value),'6');
    const gear='/items/jobset/SAM/set/770?market=Aether&save=1';
    await visit(gear);
    await visible('#tc-device-save button');
    const expected=await tab.$$eval('#tc-pieces tbody a[href^="/recipe/"]',els=>els.map(e=>e.pathname.split('/').pop()).sort());
    assert.ok(expected.length>1);
    await submit('#tc-device-save button');
    await visible('[data-step^=target-]');
    assert.deepEqual(await tab.$$eval('[data-step^=target-]',nodes=>nodes.map(e=>e.dataset.step.slice(7)).sort()),expected);
    assert.deepEqual(requests.filter(p=>/\.rkyv$|\/ultros\.wasm$/.test(p)),[]);
    await shot('device-gear');
    console.log('Device recipe, gear, market comparison, offline edit, recovery and undo passed');
};
