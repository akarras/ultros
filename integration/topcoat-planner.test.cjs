'use strict';
const assert=require('node:assert/strict');
const {test}=require('node:test');
const api=import('../ultros/static/workspace-plan.js');

const plan={recipe:'43',world:'Gilgamesh',buy:'false',inputHq:'false',outputHq:'false'};
const ore={item:5111,id:'9007199254740993',world:63,quantity:3,price:389,hq:false};
function storage(){
    const data=new Map();
    return {
        getItem:key=>data.get(key)??null,
        setItem:(key,value)=>data.set(key,value),
        removeItem:key=>data.delete(key)
    };
}
function globals(t,values){
    for(const [name,value] of Object.entries(values)){
        const prior=Object.getOwnPropertyDescriptor(globalThis,name);
        Object.defineProperty(globalThis,name,{value,configurable:true});
        t.after(()=>prior?Object.defineProperty(globalThis,name,prior):delete globalThis[name]);
    }
}

test('ingredient receipts follow the quoted recipe and starting world across buying scopes',async()=>{
    const {purchaseStore}=await api;
    const tab=storage();
    purchaseStore({...plan,scope:'world'}).save(tab,new Map([['5111:'+ore.id,ore]]));
    const read=changes=>[...purchaseStore({...plan,...changes}).read(tab).values()];
    assert.deepEqual(read({scope:'datacenter'}),[ore]);
    assert.deepEqual(read({scope:'region',outputHq:'true'}),[ore]);
    for(const change of [{recipe:'192'},{world:'Cactuar'},{buy:'true'},{inputHq:'true'}]){
        assert.deepEqual(read(change),[]);
    }
    const ingot={...ore,item:5057,hq:true};
    const buy={buy:'true',outputHq:'true'};
    purchaseStore({...plan,...buy}).save(tab,new Map([['5057:'+ingot.id,ingot]]));
    assert.deepEqual(read({...buy,inputHq:'true'}),[ingot]);
    assert.deepEqual(read({...buy,outputHq:'false'}),[]);
    assert.deepEqual(read({}),[ore]);
});

test('overlapping legacy receipts count once and never return after undo or clear',async()=>{
    const {purchaseStore}=await api;
    const tab=storage();
    const store=purchaseStore(plan);
    const other={...ore,id:'9007199254740992',world:79};
    const legacy=scope=>'ultros.recipe.purchases.v1.43.Gilgamesh-'+scope+'.false.false';
    tab.setItem(legacy('world'),JSON.stringify([ore]));
    tab.setItem(legacy('datacenter'),JSON.stringify([ore,other]));
    tab.setItem(legacy('region'),JSON.stringify([other]));
    for(const change of [{world:'Cactuar'},{recipe:'192'},{inputHq:'true'},{buy:'true'}]){
        assert.equal(purchaseStore({...plan,...change}).read(tab).size,0);
    }
    const rows=store.read(tab);
    assert.deepEqual([...rows.values()],[ore,other]);
    rows.delete('5111:'+ore.id);
    store.save(tab,rows);
    assert.deepEqual([...store.read(tab).values()],[other]);
    store.save(tab,new Map());
    assert.equal(store.read(tab).size,0);
    store.clear(tab);
    assert.equal(store.read(tab).size,0);
    for(const scope of ['world','datacenter','region'])assert.equal(tab.getItem(legacy(scope)),null);
});

test('an oversized legacy merge cannot silently drop purchases or overwrite a receipt',async()=>{
    const {purchaseStore}=await api;
    const tab=storage();
    const store=purchaseStore(plan);
    const stacks=Array.from({length:512},(_,index)=>({...ore,id:String(index+1)}));
    tab.setItem('ultros.recipe.purchases.v1.43.Gilgamesh-world.false.false',JSON.stringify(stacks));
    const full=store.read(tab);
    assert.equal(full.size,512);
    full.set('5111:'+ore.id,ore);
    assert.throws(()=>store.save(tab,full));
    tab.setItem('ultros.recipe.purchases.v1.43.Gilgamesh-region.false.false',JSON.stringify([ore]));
    assert.throws(()=>store.read(tab));
});

test('malformed receipts never send rounded IDs or unrelated data to a quote',async()=>{
    const {purchaseStore}=await api;
    const store=purchaseStore(plan);
    for(const key of ['ultros.recipe.purchases.v1.43.Gilgamesh-world.false.false',
        'ultros.recipe.purchases.v2.43.Gilgamesh.false.false']){
        const tab=storage();
        for(const raw of ['', 'null', '{}', '[{}]', ...[
            {id:Number(ore.id)},{id:'0'},{id:'9223372036854775808'},{quantity:10000},
            {price:0},{world:-1},{item:0},{hq:'false'}
        ].map(change=>JSON.stringify([{...ore,...change}]))]){
            tab.setItem(key,raw);
            assert.throws(()=>store.read(tab));
            assert.equal(tab.getItem(key),raw);
        }
        tab.setItem(key,JSON.stringify([{...ore,extra:'private'}]));
        assert.deepEqual([...store.read(tab).values()],[ore]);
    }
});

test('a public plan waits for explicit resume and only counts stacks on the resulting itinerary',async t=>{
    const {enable,purchaseStore}=await api;
    const {signal,effect}=await import('../ultros/static/workspace-runtime.js');
    const session=storage(),controller=new AbortController(),posts=[],tab=new EventTarget();
    const location=new URL('https://ultros.invalid/recipe/43');
    let reloads=0;
    location.reload=()=>reloads++;
    globals(t,{sessionStorage:session,navigator:{},location,addEventListener:tab.addEventListener.bind(tab),
        history:{replaceState:(_,title,url)=>{location.href=url.href;}}});
    t.after(()=>controller.abort());
    const store=purchaseStore(plan);
    store.save(session,new Map([['5111:'+ore.id,ore]]));
    function mount(active){
        const button=()=>Object.assign(new EventTarget(),{hidden:true});
        const options=Object.assign(new EventTarget(),{elements:{purchases:{disabled:!active}}});
        const status={},summary={},refresh=button(),clear=button(),check=button();
        check.closest=()=>({dataset:{listing:'1',item:'5111',stop:'63',quantity:'1',price:'400',hq:'false'}});
        const nodes={
            '#tc-plan':{dataset:{...plan,purchases:String(active)}},'#tc-plan-message':{},
            '#tc-plan-share':{href:'https://ultros.invalid/recipe/43?world=Gilgamesh&buy-scope=region'},
            '#tc-plan-options':options,'#tc-purchase-message':status,'#tc-plan-results':new EventTarget(),
            '#tc-unlock':clear,'#tc-refresh-stops':refresh,'#tc-paid-balance':summary
        };
        if(active)nodes['#tc-plan-private']={replaceChildren(){}};
        enable({one:s=>nodes[s],all:()=>active?[]:[check],lifetime:controller.signal},
            {signal,effect,snapshot:async (_,url,body)=>{
                posts.push(JSON.parse(body));
                return {querySelector:s=>nodes[s]};
            }});
        return {status,summary,refresh,clear,check,options};
    }
    const publicPlan=mount(false);
    assert.equal(posts.length,0);
    assert.equal(publicPlan.refresh.hidden,false);
    assert.equal(publicPlan.check.hidden,true);
    publicPlan.refresh.dispatchEvent(new Event('click'));
    assert.equal(reloads,1);
    assert.equal(location.searchParams.get('purchases'),'1');
    assert.equal(location.searchParams.get('world'),'Gilgamesh');
    assert.equal(location.searchParams.get('buy-scope'),'region');
    assert.doesNotMatch(location.href,/5111|9007199254740993/);
    const active=mount(true);
    await Promise.resolve();
    assert.deepEqual(posts,[{purchases:[ore],stock:{}}]);
    assert.match(active.status.textContent,/0 of 1 saved/);
    assert.equal(active.summary.hidden,true);
    assert.equal(active.clear.hidden,false);
    const carries=changes=>{
        const formData=new FormData();
        for(const [key,value] of Object.entries({world:plan.world,'output-source':'craft',purchases:'1',...changes})){
            formData.set(key,value);
        }
        active.options.dispatchEvent(Object.assign(new Event('formdata'),{formData}));
        return formData.has('purchases');
    };
    assert.ok(carries({'buy-scope':'region','output-hq':'true'}));
    for(const change of [{world:'Cactuar'},{'output-source':'buy'},{'require-hq':'true'}]){
        assert.equal(carries(change),false);
    }
    assert.deepEqual([...store.read(session).values()],[ore]);
    store.clear(session);
    const missing=mount(true);
    await Promise.resolve();
    assert.match(missing.status.textContent,/No saved purchases/);
    assert.equal(location.searchParams.has('purchases'),false);
    assert.equal(missing.options.elements.purchases.disabled,true);
});

test('Back restores the latest same-tab receipt before another world-scope edit',async t=>{
    const {enable,purchaseStore}=await api;
    const {signal,effect,flush}=await import('../ultros/static/workspace-runtime.js');
    const session=storage(),controller=new AbortController(),tab=new EventTarget();
    const location=new URL('https://ultros.invalid/recipe/43?world=Gilgamesh&buy-scope=world');
    globals(t,{sessionStorage:session,navigator:{},location,addEventListener:tab.addEventListener.bind(tab),
        history:{replaceState:(_,title,url)=>{location.href=url.href;}}});
    t.after(()=>controller.abort());
    const store=purchaseStore(plan);
    const checks=['1','2'].map(listing=>({closest:()=>({dataset:{
        listing,item:'5111',stop:'63',quantity:'1',price:'400',hq:'false'
    }})}));
    const marker={disabled:true},refresh=new EventTarget(),status={};
    let change;
    const nodes={
        '#tc-plan':{dataset:{...plan,purchases:'false'}},'#tc-plan-share':{href:location.href},
        '#tc-plan-options':Object.assign(new EventTarget(),{elements:{purchases:marker}}),
        '#tc-plan-results':{addEventListener(type,fn){if(type==='change')change=fn;}},
        '#tc-refresh-stops':refresh,'#tc-purchase-message':status
    };
    enable({one:s=>nodes[s],all:s=>s.includes('checkbox')?checks:[],lifetime:controller.signal},{signal,effect});
    const tick=check=>{check.checked=true;change({target:check});flush();};
    const restore=()=>{tab.dispatchEvent(Object.assign(new Event('pageshow'),{persisted:true}));flush();};
    const paid=()=>[...store.read(session).values()].map(row=>row.id);
    tick(checks[0]);
    const dc=store.read(session);
    dc.set('5111:3',{...ore,id:'3',world:79});
    store.save(session,dc);
    restore();
    tick(checks[1]);
    assert.deepEqual(paid(),['1','3','2']);
    assert.match(status.textContent,/2 of 3 saved/);

    const key='ultros.recipe.purchases.v2.43.Gilgamesh.false.false';
    session.setItem(key,'broken');
    restore();
    assert.match(status.textContent,/Unable to read/);
    tick(checks[0]);
    assert.equal(session.getItem(key),'broken');

    store.clear(session);
    restore();
    assert.ok(marker.disabled);
    assert.ok(checks.every(c=>!c.checked));
    assert.equal(location.searchParams.has('purchases'),false);
    store.save(session,dc);
    restore();
    assert.ok(checks.every(c=>c.hidden));
    assert.match(refresh.textContent,/Resume purchases.*2/);
    tick(checks[1]);
    assert.deepEqual(paid(),['1','3'],'a restored public quote still requires explicit resume');
    controller.abort();
    store.clear(session);
    restore();
    assert.ok(checks.every(c=>c.hidden),'a detached plan no longer responds to Back');
});

test('stock changes reprice the active plan without discarding drafts',async t=>{
    const {enable}=await api;
    const tab=new EventTarget(),controller=new AbortController();
    const local=storage(),session=storage(),warnings=[];
    let reloads=0,editing=false;
    const key='ultros.craft.on_hand.v1';
    local.setItem(key,'{"5111":2}');
    session.setItem('ultros.stock.pricing.v1','1');
    globals(t,{
        addEventListener:tab.addEventListener.bind(tab),localStorage:local,sessionStorage:session,
        location:{hash:'',reload(){reloads++;}},navigator:{}
    });
    t.after(()=>controller.abort());
    const nodes={
        '#tc-plan':{dataset:{...plan,stock:'true'}},
        '#tc-plan-message':{},
        '#tc-plan-private':{before:warning=>warnings.push(warning)}
    };
    const priced=new Promise(resolve=>{
        nodes['#tc-plan-private'].replaceChildren=resolve;
    });
    enable({
        one:selector=>selector.includes('.tc-plan-pending') ? editing : nodes[selector],
        el:(_,textContent)=>({textContent,setAttribute(){}}),revision:'',lifetime:controller.signal
    },{
        signal:value=>()=>value,
        snapshot:async (_,url,body)=>({querySelector:()=>JSON.parse(body)})
    });
    assert.deepEqual(await priced,{purchases:[],stock:{5111:2}});
    const changed=key=>tab.dispatchEvent(Object.assign(new Event('storage'),{key}));
    const restore=()=>tab.dispatchEvent(Object.assign(new Event('pageshow'),{persisted:true}));
    restore();
    changed('unrelated');
    assert.equal(reloads,0);
    changed(key);
    changed(null); // localStorage.clear()
    assert.equal(reloads,2);
    editing=true;
    tab.dispatchEvent(new Event('ultros:stock'));
    changed(key);
    changed(key);
    assert.equal(reloads,2);
    assert.equal(warnings.length,1);
    assert.match(warnings[0].textContent,/Stock changed/);
    editing=false;
    local.removeItem(key);
    restore();
    assert.equal(reloads,3);
    controller.abort();
    changed(key);
    restore();
    assert.equal(reloads,3);
});

test('a late stock quote cannot overwrite a newer inventory warning during an edit',async t=>{
    const {enable}=await api;
    const tab=new EventTarget(),controller=new AbortController();
    const started=Promise.withResolvers(),response=Promise.withResolvers();
    const warnings=[],applied=[];
    globals(t,{
        addEventListener:tab.addEventListener.bind(tab),navigator:{},location:{hash:''},
        localStorage:{getItem:()=>'{"5111":2}'},sessionStorage:{getItem:()=>'1'}
    });
    t.after(()=>controller.abort());
    const nodes={
        '#tc-plan':{dataset:{...plan,stock:'true'}},'#tc-plan-message':{},
        '#tc-plan-private':{before:n=>warnings.push(n),replaceChildren:n=>applied.push(n)}
    };
    enable({
        one:s=>s.includes('dialog[open]')?{}:nodes[s],el:()=>({setAttribute(){}}),
        revision:'',lifetime:controller.signal
    },{
        signal:value=>()=>value,
        snapshot(){started.resolve();return response.promise;}
    });
    await started.promise;
    tab.dispatchEvent(Object.assign(new Event('storage'),{key:'ultros.craft.on_hand.v1'}));
    response.resolve({querySelector:()=>({})});
    await Promise.resolve();
    assert.equal(warnings.length,1);
    assert.deepEqual(applied,[]);
    assert.equal(nodes['#tc-plan-message'].textContent,'');
});
