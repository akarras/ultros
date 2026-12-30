const assert=require('node:assert/strict');
const {join}=require('node:path');
const reveal=require('./topcoat-reveal.cjs');

// Project writes go through the account document, with or without JavaScript.
// Use an owner and a collaborator and deliberately replay a stale form.
module.exports=async function project(browser,base,world,artifacts){
    assert.ok(['127.0.0.1','localhost','[::1]'].includes(base.hostname));
    const key=Date.now();
    const contexts=[],errors=[],requests=[];
    let owner,member,id;
    const go=async(tab,path)=>{
        const r=await tab.goto(new URL(path,base).href,{waitUntil:'domcontentloaded',timeout:80000});
        assert.equal(r.status(),200,path);
        assert.equal(r.headers()['x-ultros-renderer'],'server',path);
    };
    const account=async user=>{
        const context=await browser.createBrowserContext();
        contexts.push(context);
        const tab=await context.newPage();
        tab.setDefaultTimeout(35000);
        tab.on('pageerror',e=>errors.push(e.message));
        tab.on('request',r=>requests.push(new URL(r.url()).pathname));
        await tab.setCookie(...Object.entries({TOPCOAT:'1',HOME_WORLD:world,theme_mode:'dark',HIDE_ADS:'true',theme_palette:'ishgard'})
            .map(([name,value])=>({name,value,url:base.href})));
        await go(tab,'/test/login?user_id='+user+'&username=Builder'+user+'&redirect=/list');
        return tab;
    };
    const api=(tab,path,method='GET',body)=>tab.evaluate(async({path,method,body})=>{
        const r=await fetch('/api/v1/'+path,{method,headers:{'Content-Type':'application/json'},body:body?JSON.stringify(body):undefined});
        if(!r.ok)throw Error(path+' failed with '+r.status);
        const text=await r.text();
        return text?JSON.parse(text):null;
    },{path,method,body});
    const submit=async(tab,selector,status='saved')=>{
        const button=selector+' button[type=submit]';
        await tab.waitForSelector(button,{visible:true});
        await tab.$eval(button,el=>el.scrollIntoView({block:'center'}));
        const [r]=await Promise.all([tab.waitForNavigation({waitUntil:'domcontentloaded'}),tab.click(button)]);
        assert.equal(r.status(),200,selector);
        assert.equal(r.headers()['x-ultros-renderer'],'server',tab.url());
        assert.equal(new URL(tab.url()).searchParams.get('status'),status,selector+' '+tab.url());
    };
    // Save appears once something changed, so say that it did.
    const set=(tab,sel,val)=>tab.$eval(sel,(n,v)=>{n.value=v;n.dispatchEvent(new Event('input',{bubbles:true}))},val);
    const follow=async(tab,selector)=>{
        await tab.waitForSelector(selector,{visible:true});
        await tab.$eval(selector,n=>n.scrollIntoView({block:'center'}));
        await require('./topcoat-follow.cjs').landed(tab,()=>tab.click(selector),selector);
    };
    const checkFill=async(tab,form)=>{
        const action=form+' .tc-count-shortcut';
        const field=form+' input[type=number]';
        await tab.waitForSelector(action,{visible:true});
        await tab.$eval(action,n=>n.scrollIntoView({block:'center'}));
        assert.equal(await tab.$eval(action,n=>n.textContent),'Fill');
        await tab.click(action);
        assert.ok(await tab.$eval(field,n=>n.value===n.dataset.requested && n.value!==n.defaultValue));
        assert.equal(await tab.$eval(action,n=>n.textContent),'Undo');
        await tab.keyboard.press('Enter');
        assert.ok(await tab.$eval(field,n=>n.value===n.defaultValue));
        assert.equal(await tab.$eval(action,n=>n.textContent),'Fill');
    };
    const shot=async(tab,label)=>{
        assert.ok(await tab.evaluate(()=>document.documentElement.scrollWidth<=innerWidth+1),label+' fits viewport');
        await tab.screenshot({path:join(artifacts,'project-'+label+'.png')});
    };
    try{
        owner=await account(key);
        member=await account(key+1);
        await owner.setViewport({width:1440,height:925});
        await member.setViewport({width:320,height:815});
        const name='Workshop <Fixtures> '+key;
        const data=await api(owner,'world_data');
        const home=data.regions.flatMap(r=>r.datacenters.flatMap(d=>d.worlds)).find(v=>v.name===world);
        await api(owner,'list/create','POST',{name,wdr_filter:{World:home.id}});
        id=(await api(owner,'list')).find(x=>x.list.name===name).list.id;
        const path='/list/'+id;
        const edit='list/'+id+'/';
        const share=permission=>api(owner,edit+'share/user','POST',{user_id:key+1,permission});
        const ore=async()=> (await api(owner,'list/'+id))[1].find(r=>r.item_id===5111);
        await api(owner,edit+'add/item','POST',{id:0,list_id:id,item_id:5111,hq:null,quantity:5,acquired:1,target_price:42});
        await share('Write');
        await go(owner,path+'?travel=world');
        await follow(owner,'.tc-shop-tools a[href$="#tc-list-settings"]');
        await owner.waitForSelector('.tc-list-settings[open] input[name=name]',{visible:true});
        assert.equal(new URL(owner.url()).searchParams.get('travel'),'world');
        await go(owner,path+'?travel=world');
        await checkFill(owner,'form.tc-progress');
        assert.equal((await ore()).acquired,1,'Filling the field does not save it');
        const savedCount=value=>owner.waitForFunction(expected=>
            document.querySelector('#tc-shopping .tc-cart-done')?.textContent===expected,{},value+' of 5');
        await owner.waitForSelector('.tc-list-live .tc-online');
        await owner.click('.tc-progress .tc-count-shortcut');
        // Keep keyboard focus on the count shortcut through a live refresh.
        await owner.$eval('.tc-progress button[type=submit]',button=>button.click());
        await savedCount(5);
        assert.ok(await owner.$eval('.tc-count-shortcut',n=>n===document.activeElement));
        assert.equal((await ore()).acquired,5);
        assert.equal(await owner.$eval('#tc-row-filter a:last-child',a=>a.textContent),'Still needed · 0');
        await follow(owner,'#tc-row-filter a:last-child');
        assert.equal(await owner.$('#tc-shopping-rows'),null);
        await follow(owner,'#tc-row-filter a:first-child');
        await owner.waitForSelector('.tc-count-shortcut',{visible:true});
        assert.equal(await owner.$eval('.tc-count-shortcut',n=>n.textContent),'Reset');
        await owner.click('.tc-count-shortcut');
        assert.equal(await owner.$eval('.tc-progress input',n=>n.value),'0');
        await owner.focus('.tc-progress input');
        await owner.keyboard.press('ArrowUp');
        await owner.click('.tc-progress button[type=submit]');
        await savedCount(1);
        await owner.type('#tc-find-item','Iron Plate');
        await follow(owner,'#tc-add-search button');
        await follow(owner,'#tc-item-matches button[value=build]');
        assert.equal(await owner.$eval('#tc-find-recipe input[type=search]',n=>n.value),'Iron Plate');
        assert.equal(new URL(owner.url()).searchParams.get('travel'),'world');
        // Both searches are native forms and keep the current travel scope.
        await owner.setJavaScriptEnabled(false);
        await follow(owner,'#tc-find-recipe button[value=shop]');
        assert.equal(new URL(owner.url()).hash,'#tc-find-item');
        assert.equal(await owner.$eval('#tc-find-item',n=>n.value),'Iron Plate');
        assert.equal(new URL(owner.url()).searchParams.get('travel'),'world');
        await follow(owner,'#tc-item-matches button[value=build]');
        await owner.setJavaScriptEnabled(true);
        const found=await owner.$$eval('.tc-add-goal',rows=>rows.map(r=>[r.querySelector('a').textContent,r.elements.recipe.value]));
        const recipe=found.find(([name])=>name==='Iron Plate')?.[1];
        assert.ok(recipe,'Recipe search for Iron Plate returned '+JSON.stringify(found));
        const add='.tc-add-goal:has(input[name=recipe][value="'+recipe+'"])';
        await set(owner,add+' [name=count]',2);
        await submit(owner,add);
        assert.equal(await owner.$eval('#tc-project h1',el=>el.textContent),name);
        await shot(owner,'build');
        const goal='#tc-goal-'+recipe+' form:has(input[value=target])';
        // A count typed before the live script arrives still needs its Save.
        const late=r=>r.url().includes('workspace-collaboration')?setTimeout(()=>r.continue(),1500):r.continue();
        await member.setRequestInterception(true);
        member.on('request',late);
        await go(member,path+'?mode=build');
        await set(member,goal+' [name=count]',5);
        await member.waitForSelector('#tc-list-room[data-quiet]');
        await member.waitForSelector(goal+' button[type=submit]',{visible:true});
        member.off('request',late);
        await member.setRequestInterception(false);
        await go(member,path+'?mode=build');
        assert.equal(await member.$('.tc-list-settings'),null);
        assert.equal(await member.$eval(goal+' input[name=count]',n=>n.value),'2');
        // Start a real draft before the owner writes. Otherwise a fast live
        // refresh replaces the untouched form and the second edit is valid.
        await member.waitForSelector('.tc-list-live');
        const version=await member.$eval(goal+' [name=count]',field=>{
            field.value='4';
            field.dispatchEvent(new Event('input',{bubbles:true}));
            return field.form.elements.version.value;
        });
        await set(owner,goal+' [name=count]',3);
        await submit(owner,goal);
        assert.notEqual(await owner.$eval(goal+' [name=version]',n=>n.value),version);
        assert.equal(await member.$eval(goal+' [name=version]',n=>n.value),version);
        assert.equal(await member.$eval(goal+' [name=count]',n=>n.value),'4');
        await submit(member,goal,'changed');
        assert.equal(await member.$eval(goal+' [name=count]',n=>n.value),'3');
        await go(member,path+'?mode=craft');
        const step='#tc-step-5057';
        await member.waitForSelector(step);
        await member.click(step+' summary');
        assert.ok(await member.$eval(step+' .tc-step-materials .tc-scroll',n=>
            n.scrollWidth<=n.clientWidth+1 && !!n.querySelector('[data-column="Short"]')),
            'Missing materials should be visible without sideways scrolling on a phone');
        await shot(member,'craft-mobile');
        await set(member,step+' [name=stock]',1);
        await submit(member,step);
        assert.equal(await member.$eval(step+' [name=stock]',n=>n.value),'1');
        await go(owner,path+'?mode=craft');
        assert.equal(await owner.$eval(step+' [name=stock]',n=>n.value),'1');
        await shot(owner,'craft');
        const initial=await ore();
        assert.ok(initial.quantity>5,'combined ingredients exceed manual demand');
        const line='#tc-line-'+initial.id;
        await go(member,path+'?buy=true&remaining=1&sort=acquired-desc&find=Iron+Ore&lang=en');
        await member.waitForSelector(line);
        assert.equal(await member.$(line+' .tc-edit-row'),null);
        const progress=line+' .tc-doc-progress';
        await checkFill(member,progress);
        assert.deepEqual(await ore(),initial,'Recipe demand and acquired counts remain unchanged before Save');
        await set(member,progress+' [name=complete]',4);
        await submit(member,progress);
        assert.equal(new URL(member.url()).searchParams.get('remaining'),'1');
        assert.equal(new URL(member.url()).searchParams.get('find'),'Iron Ore');
        assert.equal(new URL(member.url()).searchParams.get('sort'),'acquired-desc');
        assert.equal((await ore()).acquired,4);
        assert.equal((await ore()).quantity,initial.quantity);
        await member.click(line+' .tc-manual summary');
        await shot(member,'shop-mobile');
        await set(member,line+' .tc-manual [name=count]',2);
        await submit(member,line+' .tc-manual');
        assert.equal(new URL(member.url()).searchParams.get('lang'),'en');
        assert.equal(new URL(member.url()).searchParams.get('remaining'),'1');
        assert.equal(new URL(member.url()).searchParams.get('find'),'Iron Ore');
        assert.equal(new URL(member.url()).searchParams.get('sort'),'acquired-desc');
        const newOre=await ore();
        assert.equal(newOre.quantity,initial.quantity-3);
        assert.equal(newOre.target_price,42);
        assert.equal(newOre.acquired,4);
        await require('./topcoat-project-counts.cjs')({owner,member,go,submit,set,path,goal,ore,line});

        await go(owner,path+'?mode=optimize');
        await owner.waitForSelector('#tc-proposal table');
        await shot(owner,'optimize');
        const apply='#tc-proposal form';
        if(await owner.$(apply))await submit(owner,apply);
        await go(member,path+'?mode=activity');
        await member.waitForSelector('.tc-log li');
        await shot(member,'activity');
        // Revoke write permission after rendering the old form. The server
        // must independently re-check the grant when the old tab commits.
        // Disable live updates so the browser still has the original form.
        await member.setJavaScriptEnabled(false);
        await go(member,path+'?mode=build');
        await share('Read');
        await set(member,goal+' [name=count]',8);
        await submit(member,goal,'failed');
        assert.equal(await member.$('#tc-project-body form'),null);
        await member.setJavaScriptEnabled(true);
        await go(member,path+'?mode=craft');
        assert.equal(await member.$('#tc-project-body form'),null);
        await go(owner,path+'?mode=build');
        assert.equal(await owner.$eval(goal+' [name=count]',n=>n.value),'3');
        await owner.setJavaScriptEnabled(false);
        await go(owner,path+'?mode=build');
        await owner.click('.tc-list-settings summary');
        await set(owner,'.tc-list-settings input[name=name]',name+' updated');
        await submit(owner,'.tc-list-settings');
        assert.equal(await owner.$eval('h1',n=>n.textContent),name+' updated');
        await set(owner,goal+' [name=complete]',2);
        await submit(owner,goal);
        assert.equal(await owner.$eval(goal+' [name=complete]',n=>n.value),'2');
        await reveal(owner,'.tc-remove-goal button[type=submit]');
        await submit(owner,'.tc-remove-goal');
        assert.equal(await owner.$('.tc-goal'),null);
        assert.deepEqual(errors,[]);
        assert.ok(!requests.some(s=>s.endsWith('.wasm')));
        console.log('Topcoat crafting project, combined materials, permissions and stale writes passed');
    }finally{
        if(id)await api(owner,'list/'+id+'/delete','DELETE').catch(()=>{});
        for(const c of contexts)await c.close();
    }
};
