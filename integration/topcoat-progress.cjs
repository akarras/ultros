'use strict';
const assert=require('node:assert/strict');

// Called from the two-account collaboration suite, after 4/8 is confirmed.
module.exports=async function progress({member,memberId,id,list,api,edit,share,go,online,field}){
    const banner='#tc-pending-progress';
    const prefix='ultros.shopping-progress.v1.'+memberId+'.'+id+'.';
    const pending=()=>member.evaluate(prefix=>Object.keys(localStorage).filter(k=>k.startsWith(prefix))
        .map(k=>JSON.parse(localStorage.getItem(k))),prefix);
    const marker=selector=>member.waitForSelector(banner+' '+selector,{visible:true});
    const row=async()=>(await api(list))[1].find(x=>x.item_id===5057);
    const count=qty=>member.waitForFunction((field,qty)=>document.querySelector(field)?.defaultValue===String(qty),{},field,qty);
    const saved=async qty=>{
        await member.waitForFunction(b=>document.querySelector(b)?.hidden===true,{},banner);
        assert.deepEqual(await pending(),[]);
        await count(qty);
        assert.equal((await row()).acquired,qty);
    };
    const submit=qty=>member.$eval(field,(input,value)=>{
        input.value=String(value);
        input.dispatchEvent(new Event('input',{bubbles:true}));
        input.form.requestSubmit();
    },qty);
    const offline=async qty=>{
        await member.setOfflineMode(true);
        await member.waitForFunction(sel=>!navigator.onLine &&
            document.querySelector(sel)?.form.querySelector('button').textContent==='Save offline',{},field);
        await submit(qty);
        await marker('li');
        const [draft]=await pending();
        assert.equal(draft.body.acquired,qty);
        assert.equal(draft.state,'queued');
        assert.deepEqual(Object.keys(draft.body).sort(),['acquired','hq','id','item_id','list_id','quantity']);
        assert.ok(await member.$eval(field,n=>n.readOnly));
        assert.ok(await member.evaluate(()=>document.documentElement.scrollWidth<=innerWidth+1));
    };
    const reconnect=async()=>{
        await member.setOfflineMode(false);
        await member.waitForFunction(()=>navigator.onLine);
    };
    const posts=[];
    member.on('request',r=>{
        const u=new URL(r.url());
        if(r.method()==='POST' && u.pathname==='/api/v1/list/item/edit')posts.push(u);
    });
    await member.waitForSelector(banner);
    await count(4);
    await offline(5);
    const increase=banner+' [data-step="1"]';
    await member.focus(increase);
    await member.keyboard.press('Enter');
    assert.ok(await member.$eval(increase,n=>n===document.activeElement));
    assert.equal((await pending())[0].body.acquired,6);
    assert.equal((await pending())[0].expected,4);
    assert.match(await member.$eval('form[data-item="5057"] output a',e=>e.textContent),/6 \/ 8/);
    await member.click(banner+' [data-step="-1"]');
    assert.equal((await pending())[0].body.acquired,5);
    assert.equal((await row()).acquired,4);
    // A price edit is independent of the acquired count.
    await api('list/item/edit','POST',{...await row(),target_price:444});
    await reconnect();
    await saved(5);
    await online();
    assert.equal((await row()).target_price,444);
    assert.equal(posts.length,1);
    assert.equal(posts[0].searchParams.get('viewer'),String(memberId));
    assert.equal(posts[0].searchParams.get('expected_acquired'),'4');
    assert.equal(posts[0].searchParams.get('shopping_only'),'true');

    // A different confirmed count is never overwritten, even after reload.
    await offline(6);
    await edit(3);
    await reconnect();
    await member.waitForFunction(sel=>document.querySelector(sel)?.textContent.includes('List changed'),{},banner);
    await count(3);
    assert.equal(posts.length,1);
    assert.equal((await pending())[0].state,'changed');
    await go(member,'/list');
    const item=await member.waitForSelector('.tc-progress-directory a',{visible:true});
    assert.match(await item.evaluate(n=>n.textContent),/1 to review/);
    // A changed row may be on a different page, filtered out, completed
    // or removed. The review link must reach it without mutating its count.
    const changedId=(await row()).id;
    await go(member,'/'+list+'?find=5111');
    await online();
    assert.equal(await member.$(field),null);
    const review=await marker('li a[href*="?review="]');
    assert.equal(await review.evaluate(n=>n.search),'?review='+changedId);
    await Promise.all([member.waitForNavigation({waitUntil:'domcontentloaded'}),review.click()]);
    await online();
    assert.equal(await member.$$eval('.tc-shopping-items tbody tr',rows=>rows.length),1);
    assert.equal(await member.$eval(field,n=>n.closest('tr').id),'tc-line-'+changedId);
    await marker('li');
    assert.equal((await row()).acquired,3);
    assert.equal(posts.length,1);
    await marker('li [data-resolve]:enabled');
    assert.equal(await member.$eval(banner+' li [data-discard]',n=>n.textContent),'Keep 3');
    assert.equal(await member.$eval(banner+' li [data-resolve]',n=>n.textContent),'Set to 6');
    await member.click(banner+' li [data-discard]');
    await saved(3);
    await go(member,'/'+list+'?review=2147483647');
    await member.waitForSelector('.tc-shop-filter');
    assert.match(await member.$eval('.tc-shop-filter',n=>n.textContent),/no longer on this list/);
    assert.equal(await member.$('form.tc-progress'),null);
    await Promise.all([member.waitForNavigation({waitUntil:'domcontentloaded'}),member.click('.tc-shop-filter a')]);
    await online();
    await count(3);

    // A collaborator may already have saved the exact count.
    await offline(6);
    await edit(6);
    await reconnect();
    await saved(6);
    await online();
    assert.equal(posts.length,1);

    // A read-only grant prevents any retry. Regaining edit access still
    // requires an explicit action before sending the old count.
    await offline(7);
    await share('Read');
    await reconnect();
    await member.waitForFunction(()=>document.querySelector('#tc-list-watch')?.dataset.editable==='false');
    assert.equal(posts.length,1);
    assert.equal((await pending())[0].state,'locked');
    await share('Write');
    await member.waitForSelector('form.tc-progress[data-item="5057"][data-queued] output a',{visible:true});
    assert.equal(await member.$eval(field,n=>n.readOnly),true);
    await marker('> div button:enabled');
    assert.equal(posts.length,1);
    await member.click(banner+' > div button');
    await saved(7);
    assert.equal(posts.length,2);
    await online();

    // Simulate a lost acknowledgement after the server has committed. A
    // retry must reconcile with the fresh row before it considers a POST.
    await member.evaluate(()=>{
        const send=window.fetch;
        window.fetch=async(...args)=>{
            const response=await send(...args);
            if(response.url.includes('/list/item/edit') && response.ok) {
                window.fetch=send;
                throw new TypeError('Lost acknowledgement');
            }
            return response;
        };
    });
    await submit(8);
    const keep='form.tc-progress[data-item="5057"] output button';
    await member.waitForSelector(keep,{visible:true});
    assert.equal((await row()).acquired,8);
    assert.equal(posts.length,3);
    await member.click(keep);
    await marker('> div button:enabled');
    assert.equal((await pending())[0].state,'check');
    await member.click(banner+' > div button');
    await saved(8);
    await online();
    assert.equal(posts.length,3);

    // Start editing a second row, save this one and leave a draft intact.
    const other='form.tc-progress[data-item="5111"] input';
    await member.$eval(other,input=>{
        input.value='1';
        input.dispatchEvent(new Event('input',{bubbles:true}));
    });
    const origin=await member.evaluate(()=>performance.timeOrigin);
    await submit(5);
    await count(5);
    await member.waitForFunction(()=>document.querySelector('.tc-list-live [role=status]').textContent.includes('pending'));
    assert.equal(await member.$eval(other,input=>input.value),'1');
    assert.equal(await member.evaluate(()=>performance.timeOrigin),origin);
    await member.$eval(other,input=>{
        input.value=input.defaultValue;
        input.dispatchEvent(new Event('input',{bubbles:true}));
    });
    await online();
    assert.equal((await row()).acquired,5);
    assert.equal(posts.length,4);

    // Another tab sees the draft without a refresh. The classic editor's
    // pause marker blocks all writes until its own local work is resolved.
    const directory=await member.browserContext().newPage();
    try{
        await go(directory,'/list');
        await member.bringToFront();
        await offline(7);
        const link='.tc-progress-directory a[href^="/list/'+id+'#"]';
        await directory.waitForSelector(link,{visible:true});
        const pause='ultros.listdoc.write-paused.v1.'+memberId+'.'+id;
        await member.evaluate(k=>localStorage.setItem(k,'1'),pause);
        await reconnect();
        await member.waitForFunction(sel=>document.querySelector(sel)?.textContent.includes('full editor'),{},banner);
        assert.equal((await row()).acquired,5);
        assert.equal(posts.length,4);
        await member.evaluate(k=>localStorage.removeItem(k),pause);
        await go(member,'/'+list);
        await saved(7);
        await online();
        await directory.waitForSelector(link,{hidden:true});
        assert.equal(posts.length,5);
    } finally {
        await directory.close();
    }
    // Pausing live prices must not hide a successful save or stale totals.
    await member.click('.tc-list-live button');
    await submit(6);
    await count(6);
    await marker('a');
    assert.equal(await member.$eval(banner+' a',a=>a.textContent),'Reload current totals');
    await member.click('.tc-list-live button');
    await saved(6);
    await online();
    assert.equal(posts.length,6);
    // An explicit choice is scoped to the count on screen. Another edit
    // between the prompt and the answer must ask again, without a write.
    await offline(8);
    await edit(4);
    await reconnect();
    await count(4);
    await online();
    await marker('li [data-resolve]:enabled');
    const resolve=banner+' li [data-resolve]';
    assert.equal(await member.$eval(resolve,n=>n.textContent),'Set to 8');
    assert.equal(await member.$eval(banner+' [data-discard]',n=>n.textContent),'Keep 4');
    await member.click('.tc-list-live button');
    await edit(2);
    await member.click(resolve);
    await marker('a');
    assert.equal(posts.length,6);
    assert.equal((await row()).acquired,2);
    assert.equal((await pending())[0].state,'changed');
    assert.equal(await member.$(resolve),null);
    await member.click('.tc-list-live button');
    await count(2);
    await online();
    await marker('li [data-resolve]:enabled');
    assert.equal(await member.$eval(banner+' [data-discard]',n=>n.textContent),'Keep 2');
    await member.click(resolve);
    await saved(8);
    assert.equal(posts.length,7);
    assert.equal(posts[6].searchParams.get('expected_acquired'),'2');
    assert.equal((await row()).target_price,444);
    assert.ok(await member.evaluate(()=>document.documentElement.scrollWidth<=innerWidth+1));
    await online();
    // Two changed rows must be independent. Choosing the saved value on
    // one cannot implicitly confirm a different row's pending write.
    await offline(7);
    await member.$eval(other,input=>{
        input.value='2';
        input.dispatchEvent(new Event('input',{bubbles:true}));
        input.form.requestSubmit();
    });
    assert.equal((await pending()).length,2);
    const otherRow=(await api(list))[1].find(r=>r.item_id===5111);
    await edit(4);
    await api('list/item/edit','POST',{...otherRow,acquired:3});
    await reconnect();
    await member.waitForFunction(sel=>document.querySelectorAll(sel).length===2,{},banner+' [data-resolve]:enabled');
    await member.click(banner+' [data-resolve][aria-label^="Set to 7 "]');
    await count(7);
    await marker('li [data-resolve]:enabled');
    assert.equal(posts.length,8);
    assert.equal((await pending()).length,1);
    assert.equal((await pending())[0].body.item_id,5111);
    assert.equal(await member.$eval(banner+' [data-discard]',n=>n.textContent),'Keep 3');
    // Dismissing the final conflict with the keyboard returns us to
    // the reviewed item without putting the next keystroke on Save.
    await member.focus(banner+' [data-discard]');
    await member.keyboard.press('Enter');
    await saved(7);
    assert.ok(await member.$eval(other,input=>
        input.closest('tr').querySelector('th a[href]')===document.activeElement),
        'Last keyboard resolution returns focus to its own item');
    assert.equal((await api(list))[1].find(r=>r.item_id===5111).acquired,3);
    assert.equal(posts.length,8);
    await online();
    console.log('Offline counts, per-row conflict resolution, lost replies, concurrent drafts, live pause and permissions passed');
};
