'use strict';
// Destructive list actions must be tied to the account, document and review.
const assert=require('node:assert/strict');
const {join}=require('node:path');
const activate=require('./topcoat-activate.cjs');

module.exports=async function directory(browser,base,world,artifacts){
    assert.ok(['127.0.0.1','localhost','[::1]'].includes(base.hostname));
    const context=await browser.createBrowserContext();
    const tab=await context.newPage(),errors=[];
    const user=Date.now(),seed='Night shift <b>'+user;
    const ids=new Set();
    const visit=async path=>{
        const r=await tab.goto(new URL(path,base).href,{waitUntil:'domcontentloaded',timeout:90000});
        assert.equal(r.status(),200);
        assert.equal(r.headers()['x-ultros-renderer'],'server',path);
    };
    const api=(path,method='GET',body)=>tab.evaluate(async(path,method,body)=>{
        const r=await fetch('/api/v1/'+path,{method,headers:{'Content-Type':'application/json'},body:JSON.stringify(body)});
        if(!r.ok)throw Error(method+' '+path+' failed '+r.status);
        const text=await r.text();
        return text?JSON.parse(text):null;
    },path,method,body);
    const follow=async selector=>{
        const [response]=await Promise.all([tab.waitForNavigation({waitUntil:'domcontentloaded'}),activate(tab,selector)]);
        if(response)assert.equal(response.status(),200);
    };
    const shot=async name=>{
        assert.ok(await tab.evaluate(()=>document.documentElement.scrollWidth<=document.documentElement.clientWidth+1),'Overflow at '+name);
        if(artifacts)await tab.screenshot({path:join(artifacts,'directory-'+name+'.png')});
    };
    const confirm='#tc-manage-list [name=confirm]',save='#tc-manage-list button';
    const review=id=>'/list?manage='+id+'#tc-list-review';
    const submit=async status=>{
        await tab.type(confirm,'DELETE');
        await follow(save);
        assert.equal(new URL(tab.url()).searchParams.get('status'),status);
    };
    try{
        tab.setDefaultTimeout(18000);
        tab.on('pageerror',e=>errors.push(e.message));
        await tab.setCookie(...Object.entries({TOPCOAT:'1',HOME_WORLD:world,HIDE_ADS:'true',theme_mode:'dark',theme_palette:'ishgard'})
            .map(([name,value])=>({name,value,url:base.href})));
        await visit('/test/login?user_id='+user+'&username=Listkeeper'+user+'&redirect=/list');
        const home=(await api('world_data')).regions.flatMap(r=>r.datacenters.flatMap(dc=>dc.worlds)).find(w=>w.name===world);
        const create=async name=>{
            await api('list/create','POST',{name,wdr_filter:{World:home.id}});
            const id=(await api('list')).find(x=>x.list.name===name).list.id;
            ids.add(id);
            return id;
        };
        const second=await create('Acquired with tomestones');
        await visit('/list?find=tomestones');
        await tab.waitForSelector('#tc-create-list input',{visible:true});
        await tab.type('#tc-create-list input',seed);
        await follow('#tc-create-list button');
        assert.equal(new URL(tab.url()).searchParams.has('find'),false,'Clear the stale directory filter after creating a list');
        const id=(await api('list')).find(x=>x.list.name===seed).list.id;
        ids.add(id);
        assert.equal(await tab.$$eval('.tc-directory-rows li',rows=>rows.length),2);
        // A copied code can be redeemed without the Classic editor or JS.
        // Opening the control and typing a code must not spend a use.
        const invite=await api('list/'+second+'/invite/create','POST',{permission:'Read',max_uses:1});
        const guest=await browser.createBrowserContext();
        try{
            const member=await guest.newPage();
            await member.setViewport({width:320,height:760,isMobile:true,hasTouch:true});
            await member.setCookie({name:'TOPCOAT',value:'1',url:base.href},{name:'HIDE_ADS',value:'true',url:base.href});
            await member.setJavaScriptEnabled(false);
            await member.goto(new URL('/test/login?user_id='+(user+1)+'&username=Invitee&redirect=/list',base).href,
                {waitUntil:'domcontentloaded'});
            await member.click('#tc-list-join summary');
            await member.type('#tc-list-join input[name=token]',invite.id);
            assert.equal((await api('list/'+second+'/invites'))[0].uses,0);
            assert.ok(await member.evaluate(()=>document.documentElement.scrollWidth<=innerWidth+1));
            await Promise.all([member.waitForNavigation({waitUntil:'domcontentloaded'}),member.click('#tc-list-join button')]);
            assert.equal(new URL(member.url()).pathname,'/list/'+second);
            assert.equal(await member.$eval('#tc-list-watch',node=>node.dataset.access),'Viewer');
            assert.equal(await member.$('#tc-add-search'),null);
        }finally{await guest.close();}
        const row='li[data-account-list="'+id+'"]';
        const add=item=>api('list/'+id+'/add/item','POST',{id:0,item_id:item,list_id:id,quantity:8,hq:null,acquired:0});
        await tab.setViewport({width:320,height:760,isMobile:true,hasTouch:true});
        await visit('/list?find=NIGHT+SHIFT');
        await tab.waitForSelector('#tc-create-list input',{visible:true});
        assert.equal(await tab.$$eval('.tc-directory-rows li',rows=>rows.length),1);
        assert.equal(await tab.$(row+' b'),null);
        assert.equal(await tab.$eval(row+' div a',a=>a.textContent),seed);
        assert.ok(await tab.$eval(row,n=>n.getBoundingClientRect().bottom<innerHeight-60),'Existing list should be above the mobile navigation');
        assert.ok(await tab.$eval(row+' .tc-directory-main',main=>{
            const box=main.getBoundingClientRect();
            return document.elementFromPoint(box.right-4,box.bottom-5)===main.querySelector('a');
        }),'The whole list name and market open the list, separate from management actions');
        await shot('mobile');
        await tab.click('#tc-account-create');
        assert.equal(await tab.evaluate(()=>document.activeElement.form?.id),'tc-create-list');
        await tab.click(row+' .tc-menu summary');
        await follow(row+' a[href*="mode=build"]');
        await tab.waitForSelector('.tc-list-settings[open] input[name=name]',{visible:true});
        assert.equal(await tab.$eval('.tc-list-settings input[name=name]',n=>n.value),seed);
        await tab.waitForSelector('.tc-list-live');
        await visit('/list');
        await tab.waitForSelector(row+' .tc-active-list',{visible:true});
        assert.equal(await tab.$$eval('.tc-directory-rows .tc-active-list',marks=>marks.length),1);
        await tab.click(row+' .tc-menu summary');
        await follow(row+' .tc-review-link');
        assert.equal(await tab.$eval('#tc-manage-list [name=list]',n=>Number(n.value)),id);
        await shot('review');
        await follow('#tc-manage-list a');
        assert.equal(await tab.$('#tc-list-review'),null);
        assert.equal((await api('list')).length,2);
        await tab.setViewport({width:1240,height:860,isMobile:false,hasTouch:false});
        await visit(review(id));
        // A concurrent change to a never-opened list creates a new document.
        // Ignore prior state: settings may already have opened it.
        await add(5057);
        await submit('changed');
        assert.equal((await api('list/'+id))[1].length,1);
        await shot('changed');
        await visit(review(id));
        const rejected=await tab.evaluate(async other=>{
            const form=document.querySelector('#tc-manage-list');
            const send=async options=>{
                const data=new FormData(form);
                for(const [k,v] of Object.entries(options))data.set(k,String(v));
                const r=await fetch(form.getAttribute('action'),{method:'POST',body:new URLSearchParams(data)});
                return [r.status,new URL(r.url).searchParams.get('status')];
            };
            return Promise.all([send({confirm:'delete'}),send({confirm:'DELETE',list:other}),send({confirm:'DELETE',viewer:1})]);
        },second);
        assert.deepEqual(rejected,[[400,null],[400,null],[200,'changed']]);
        await add(5111);
        await submit('changed');
        assert.equal((await api('list/'+id))[1].length,2);
        await visit(review(id));
        const key='ultros.listdoc.write-paused.v1.'+user+'.'+id;
        await tab.evaluate(k=>localStorage.setItem(k,'1'),key);
        await tab.type(confirm,'DELETE');
        await tab.click(save);
        await tab.waitForSelector('#tc-manage-list output a[href*="full=1"]');
        assert.equal((await api('list')).length,2);
        await tab.evaluate(k=>localStorage.removeItem(k),key);
        await follow(save);
        assert.equal(new URL(tab.url()).searchParams.get('status'),'deleted');
        ids.delete(id);
        assert.deepEqual((await api('list')).map(x=>x.list.id),[second]);
        await tab.setJavaScriptEnabled(false);
        await visit(review(second));
        await tab.type(confirm,'DELETE');
        await Promise.all([tab.waitForNavigation({waitUntil:'domcontentloaded'}),tab.keyboard.press('Enter')]);
        assert.equal(new URL(tab.url()).searchParams.get('status'),'deleted');
        ids.delete(second);
        await tab.setJavaScriptEnabled(true);
        assert.equal((await api('list')).length,0);
        assert.deepEqual(errors,[]);
        console.log('List directory edits, cancellations, version checks, draft protection and no-script deletion passed');
    }catch(error){
        console.error('Directory',new URL(tab.url()).pathname,errors);
        throw error;
    }finally{
        await tab.setJavaScriptEnabled(true);
        for(const id of ids)await api('list/'+id+'/delete','DELETE').catch(()=>{});
        await context.close();
    }
};
