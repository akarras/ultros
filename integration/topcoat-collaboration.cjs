'use strict';
// Real two-account subscriptions. The browser never renders a WebSocket
// payload. It must obtain a fresh, viewer-bound HTML fragment for each change.
const shard=require('./topcoat-shard.cjs');
const assert=require('node:assert/strict');
const activate=require('./topcoat-activate.cjs');

module.exports=async function collaboration(browser,base,world){
    const origins=require('./topcoat-test-origins.cjs')(base);
    const contexts=[],errors=[],reads=[];
    const seed=Date.now(), ownerId=seed, memberId=seed+1;
    let owner, member, id;
    const go=async(tab,path)=>{
        const r=await tab.goto(origins.url(tab,path),{waitUntil:'domcontentloaded',timeout:70000});
        assert.equal(r.status(),200);
        assert.equal(r.headers()['x-ultros-renderer'],'server',path);
    };
    async function openEditor(){
        await activate(member,'tr:has(.tc-edit-row:not([hidden])) .tc-menu > summary');
        await activate(member,'.tc-menu[open] .tc-edit-row');
        await member.waitForSelector('#tc-adjust[open]');
    }
    async function account(user){
        const context=await browser.createBrowserContext();
        contexts.push(context);
        const url=origins.register(context,user===ownerId);
        const tab=await context.newPage();
        tab.setDefaultTimeout(22000);
        tab.on('pageerror',e=>errors.push(e.message));
        await tab.setCookie(...Object.entries({TOPCOAT:'1',HOME_WORLD:world,HIDE_ADS:'true',theme_mode:'dark'})
            .map(([name,value])=>({name,value,url})));
        await go(tab,'/test/login?user_id='+user+'&username=Collaborator'+user+'&redirect=/list');
        return tab;
    }
    const api=(path,method='GET',body)=>owner.evaluate(async(path,method,body)=>{
        const r=await fetch('/api/v1/'+path,{method,headers:{'Content-Type':'application/json'},body:JSON.stringify(body)});
        if(!r.ok) throw Error(path+' failed with '+r.status);
        const text=await r.text();
        return text?JSON.parse(text):null;
    },path,method,body);
    const snapshot=r=>!!shard.args(r.request(),'list/snapshot');
    const online=()=>member.waitForSelector('.tc-list-live .tc-online');
    const state=async()=>member.evaluate(()=>({
        title:document.querySelector('#tc-shopping h1, #tc-project h1')?.textContent,
        status:document.querySelector('.tc-list-live [role=status]')?.textContent,
        visibility:document.visibilityState, current:document.activeElement?.tagName,
        access:document.querySelector('#tc-shopping .tc-dim')?.textContent,
        pending:document.querySelector('#tc-pending-progress')?.innerText.slice(0,140),
        rows:[...document.querySelectorAll('#tc-shopping tbody .tc-progress input')].map(i=>i.value)
    }));
    try{
        owner=await account(ownerId);
        member=await account(memberId);
        await member.setViewport({width:390,height:880,hasTouch:true,isMobile:true});
        const name='Two cooks <script> '+seed;
        const worlds=await api('world_data');
        const home=worlds.regions.flatMap(r=>r.datacenters.flatMap(dc=>dc.worlds)).find(w=>w.name===world);
        await api('list/create','POST',{name,wdr_filter:{World:home.id}});
        id=(await api('list')).find(row=>row.list.name===name).list.id;
        const list='list/'+id;
        const share=permission=>api(list+'/share/user','POST',{user_id:memberId,permission});
        const versions=()=>member.evaluate(async({listId,user})=>{
            const response=await fetch('/market-beta/list/versions',{
                method:'POST',headers:{'Content-Type':'application/json','X-Ultros-Viewer':String(user)},
                body:JSON.stringify([listId])
            });
            if(!response.ok || !response.headers.get('cache-control')?.includes('no-store'))throw Error('Unprotected version read');
            return response.json();
        },{listId:id,user:memberId});
        const add=item=>api(list+'/add/item','POST',{id:0,list_id:id,item_id:item,hq:null,quantity:8,acquired:0});
        const edit=async acquired=>{
            const row=(await api(list))[1].find(x=>x.item_id===5057);
            return api('list/item/edit','POST',{...row,acquired});
        };
        await add(5057);
        await share('Write');
        member.on('response',r=>{if(snapshot(r))reads.push(r.status());});
        const [catchup]=await Promise.all([
            member.waitForResponse(snapshot),
            go(member,'/'+list).then(()=>member.bringToFront()).then(online)
        ]);
        assert.equal(catchup.status(),200);
        assert.match(await shard.html(catchup),/<div data-snapshot="ready"><\/div>/,'unchanged list skips repricing on connect');
        assert.match(catchup.headers()['cache-control'],/no-store/);
        const [address,options]=shard.args(catchup.request(),'list/snapshot');
        assert.equal(address,'/'+list);
        assert.equal(JSON.parse(options).viewer,String(memberId));
        assert.equal((await state()).title,name);
        assert.equal((await versions())[id],await member.$eval('#tc-list-watch',node=>node.dataset.doc));
        const wrong=await member.evaluate(async key=>{
            const response=await fetch(location.href,{headers:{'X-Ultros-List':'snapshot','X-Ultros-Viewer':String(key)}});
            return [response.status,await response.text()];
        },ownerId);
        assert.deepEqual(wrong,[409,'']);
        const field='form.tc-progress[data-item="5057"] input';
        const [changed]=await Promise.all([
            member.waitForResponse(r=>snapshot(r)&&r.status()===200),
            edit(2)
        ]);
        const html=await shard.html(changed);
        assert.doesNotMatch(html,/<script|<html|tc-tools|adsbygoogle/);
        assert.match(html,/id="tc-shopping"/);
        await member.waitForFunction(sel=>document.querySelector(sel)?.value==='2',{},field);
        assert.ok(await member.$('.tc-edit-row:not([hidden])'));
        // A focused dialog owns its draft even if the underlying list changes.
        await openEditor();
        const qty='#tc-adjust input[name=quantity]';
        await member.$eval(qty,input=>{input.value='12';input.dispatchEvent(new Event('input',{bubbles:true}));});
        await edit(3);
        await member.waitForFunction(()=>document.querySelector('.tc-list-live [role=status]').textContent.includes('pending'));
        assert.equal(await member.$eval(qty,input=>input.value),'12');
        assert.equal(await member.$eval(field,input=>input.value),'2');
        await member.keyboard.press('Escape');
        await member.waitForFunction(sel=>document.querySelector(sel)?.value==='3',{},field);
        await member.click('.tc-list-live button');
        await member.waitForFunction(()=>document.querySelector('.tc-list-live button').textContent==='Resume');
        await add(5111);
        await member.click('.tc-list-live button');
        await member.waitForSelector('form.tc-progress[data-item="5111"]');
        await online();
        assert.ok(await member.evaluate(()=>document.documentElement.scrollWidth<=innerWidth+1));
        await go(member,'/'+list+'?mode=activity');
        await online();
        const previous=await member.$eval('.tc-log',n=>n.textContent);
        await add(5056);
        await member.waitForFunction(old=>document.querySelector('.tc-log')?.textContent!==old,{},previous);
        await go(member,'/'+list+'?mode=build');
        await online();
        const revision=await member.$eval('#tc-list-watch',n=>n.dataset.version);
        await edit(4);
        await member.waitForFunction(old=>document.querySelector('#tc-list-watch')?.dataset.version!==old,{},revision);
        await go(member,'/'+list);
        await online();
        await require('./topcoat-progress.cjs')({member,memberId,id,list,api,edit,share,go,online,field});
        // Access changes themselves must publish an update. A text field or
        // an open edit dialog must not hold the old permission on screen.
        await openEditor();
        // One transient failure must not turn the access check into a
        // price-only refresh that waits indefinitely for the open dialog.
        await member.evaluate(()=>{
            const original=window.fetch;
            window.fetch=async(url,init)=>{
                if(String(url)==='/market-beta/list/snapshot'){
                    window.fetch=original;
                    return new Response(null,{status:503});
                }
                return original(url,init);
            };
        });
        await share('Read');
        await member.waitForFunction(()=>document.querySelector('.tc-list-live [role=status]').textContent.includes('Retrying'));
        assert.ok(await member.$('#tc-adjust[open]'));
        await member.waitForFunction(()=>document.querySelector('#tc-list-watch')?.dataset.editable==='false' &&
            document.querySelector('#tc-shopping') && !document.querySelector('#tc-adjust,.tc-edit-row,.tc-progress'));
        await share('Write');
        await member.waitForSelector(field,{visible:true});
        await member.$eval(field,n=>{n.focus(); n.value='2'; n.dispatchEvent(new Event('input',{bubbles:true}));});
        await share('Read');
        await member.waitForFunction(()=>document.querySelector('#tc-list-watch')?.dataset.editable==='false' &&
            !document.querySelector('.tc-progress'));
        // A classic tab can leave a local document after the list opened.
        // It must block writes without silencing a later revocation.
        const pause='ultros.listdoc.write-paused.v1.'+memberId+'.'+id;
        const second=await member.browserContext().newPage();
        try{
            await go(second,'/list');
            await member.bringToFront();
            await second.evaluate(key=>localStorage.setItem(key,'1'),pause);
            await member.waitForFunction(()=>document.querySelector('.tc-list-live [role=status]')?.textContent==='Local edits pending');
            assert.ok(await member.$('.tc-list-live a[href*="full=1"]:not([hidden])'));
            await second.evaluate(key=>localStorage.removeItem(key),pause);
            await online();
            await member.waitForSelector('.tc-list-live a[href*="full=1"]',{hidden:true});
            await second.evaluate(key=>localStorage.setItem(key,'1'),pause);
            await member.waitForFunction(()=>document.querySelector('.tc-list-live [role=status]')?.textContent==='Local edits pending');
        }finally{
            await second.close();
        }
        await api(list+'/share/user/'+memberId,'DELETE');
        // A revocation is enough to clear the list, without another edit.
        await member.waitForFunction(()=>document.querySelector('#tc-list-room')?.childElementCount===0);
        assert.deepEqual(await versions(),{});
        assert.match((await state()).status,/access changed/);
        assert.ok(!await member.$('#tc-shopping,#tc-project,#tc-adjust'));
        assert.equal(await member.evaluate(n=>document.body.textContent.includes(n),name),false);
        assert.deepEqual(errors,[]);
        console.log('Shared list updates, pause, pending edits, project, activity and revocation passed');
    }catch(error){
        if(member)console.error('List state',await state().catch(()=>null),reads.slice(-12),errors.slice(-3));
        throw error;
    }finally{
        if(id)await api('list/'+id+'/delete','DELETE').catch(()=>{});
        for(const ctx of contexts)await ctx.close();
    }
};
