'use strict';
const assert=require('node:assert/strict');

// Iron Ore is both a manual order and a recipe requirement. Only its
// acquired count can travel through the offline queue.
module.exports=async({member,owner,go,submit,set,path,goal,ore,line})=>{
    const form=line+' form.tc-doc-progress';
    const input=form+' [name=complete]';
    const saved='#tc-pending-progress li';
    const before=await ore();
    const acquire=async amount=>{
        await member.waitForSelector(form+' .tc-count-shortcut');
        await member.setOfflineMode(true);
        await member.waitForFunction(selector=>!navigator.onLine &&
            document.querySelector(selector+' button')?.textContent==='Save offline',{},form);
        await member.$eval(input,(n,value)=>{
            n.value='0'+value;
            n.dispatchEvent(new Event('input',{bubbles:true}));
            n.form.requestSubmit();
        },amount);
        await member.waitForSelector(saved,{visible:true});
        assert.ok(await member.$eval(input,n=>n.value===n.defaultValue),'A queued padded count must not block refresh');
        assert.ok(new URL(member.url()).pathname===path,'An offline edit must not navigate');
    };
    const send=(body,kind='project_only')=>member.evaluate(async(body,kind)=>{
        const viewer=document.querySelector('.tc-tools').dataset.viewer;
        const r=await fetch('/api/v1/list/item/edit?viewer='+viewer+'&expected_acquired='+body.acquired+'&'+kind+'=true',{
            method:'POST',headers:{'Content-Type':'application/json'},body:JSON.stringify({...body,acquired:0})
        });
        return r.status;
    },body,kind);
    await go(member,path+'?mode=shop');
    await member.waitForSelector(form+'[data-row] output');
    assert.equal(await member.$('#tc-copy-start'),null,'Only owners can start an independent copy');
    assert.equal(await send(before,'shopping_only'),400,'A plain shopping draft cannot edit project demand');
    try{
        const surplus=before.quantity+2;
        await acquire(surplus);
        assert.deepEqual(await ore(),before);
        await member.setOfflineMode(false);
        await member.waitForSelector(saved,{hidden:true});
        await member.waitForFunction((input,count)=>document.querySelector(input)?.value===String(count),{},input,surplus);
        assert.deepEqual(await ore(),{...before,acquired:surplus});
        // A native submit of an unchanged field must not discard the extra units.
        await Promise.all([member.waitForNavigation({waitUntil:'domcontentloaded'}),
            member.$eval(form,f=>f.requestSubmit())]);
        assert.equal(new URL(member.url()).searchParams.get('status'),'saved');
        assert.deepEqual(await ore(),{...before,acquired:surplus});
        await acquire(3);
        assert.deepEqual(await ore(),{...before,acquired:surplus});
        await member.setOfflineMode(false);
        await member.waitForSelector(saved,{hidden:true});
        await member.waitForFunction(input=>document.querySelector(input)?.value==='3',{},input);
        const after=await ore();
        assert.deepEqual(after,{...before,acquired:3},'The target and combined demand must survive');
        await acquire(2);
        await go(owner,path+'?mode=build');
        await set(owner,goal+' [name=count]',5);
        await submit(owner,goal);
        const more=await ore();
        assert.ok(more.quantity>after.quantity,'The recipe change must increase demand');
        await member.setOfflineMode(false);
        await member.waitForFunction(selector=>document.querySelector(selector)?.textContent.includes('List changed'),{},saved);
        await member.waitForFunction((input,qty)=>Number(document.querySelector(input)?.dataset.requested)===qty,{},input,more.quantity);
        assert.equal(await member.$(saved+' [data-resolve]'),null,'Different demand requires a fresh count');
        assert.equal(await send(after),400,'The server rejects a changed projected quantity');
        assert.deepEqual(await ore(),more);
        await member.click(saved+' [data-discard]');
        await set(owner,goal+' [name=count]',3);
        await submit(owner,goal);
        assert.deepEqual(await ore(),after);
        console.log('Project shopping counts sync offline and stop on changed recipe demand');
    }finally{await member.setOfflineMode(false);}
};
