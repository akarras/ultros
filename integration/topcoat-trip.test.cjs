'use strict';
const assert=require('node:assert/strict');
const {test}=require('node:test');
const {readFileSync}=require('node:fs');
const api=import('data:text/javascript;base64,'+
    readFileSync(require.resolve('../ultros/static/workspace-trip.js')).toString('base64'));
const any={id:5,item_id:5056,hq:null,quantity:6,acquired:1};
const hq={...any,id:6,hq:true,quantity:2,acquired:0};
const row=(acquired=1,change={})=>new Map([[5,{...any,acquired,...change}],[6,hq]]);
const stack=(key,qty=3,id=5)=>({key,row:id,price:50,quantity:qty});
const a='9007199254740992', b='9007199254740993';
const route=[{world:'Home',stacks:[stack(a)]},{world:'Away',stacks:[stack(b),stack('12',2,6)]}];
const none=new Set();

test('a proposed trip forwards only travel fields and preserves the current bookmark until adopted',async()=>{
    const {travelProposal,travelAddress}=await api;
    const current=new URL('https://ultros.invalid/list/7?buy=true&lang=fr&travel=world&excluded-worlds=1&excluded-worlds=2#tc-travel');
    const draft=new URLSearchParams('travel=dc&excluded-worlds=6&excluded-worlds=9&excluded-datacenters=Alpha+%26+Beta&viewer=2&mode=build');
    const proposal=travelProposal(draft);
    assert.deepEqual(proposal,{travel:'dc','excluded-worlds':'6,9','excluded-datacenters':'Alpha & Beta'});
    const adopted=travelAddress(current,proposal);
    assert.equal(current.searchParams.get('travel'),'world');
    assert.equal(adopted,'https://ultros.invalid/list/7?buy=true&lang=fr&travel=dc&excluded-worlds=6%2C9&excluded-datacenters=Alpha+%26+Beta#tc-travel');
    assert.equal(travelAddress(adopted,travelProposal(new URLSearchParams('travel=scope'))),
        'https://ultros.invalid/list/7?buy=true&lang=fr#tc-travel');
});

test('physical stacks stay distinct and surplus never exceeds the order count',async()=>{
    const {itinerary,progress}=await api;
    const frozen=itinerary(row(),route);
    const view=acquired=>progress(frozen,row(acquired),none).flatMap(s=>s.stacks);
    assert.deepEqual(view(1).map(s=>[s.key,s.left,s.canBuy]),[[a,3,true],[b,2,false],['12',2,true]]);
    assert.deepEqual(view(3).map(s=>s.left),[1,2,2]);
    assert.deepEqual(view(4).map(s=>s.canBuy),[false,true,true]);
    assert.deepEqual(view(6).map(s=>s.done),[true,true,false]);
    assert.equal(view(6)[1].quantity,3);
    assert.deepEqual(view(2).map(s=>s.canBuy),[true,false,true],'undo restores the original ordering');
    assert.throws(()=>itinerary(row(),[{stacks:[stack(a),stack(a)]}]));
    assert.throws(()=>itinerary(row(),[{stacks:[stack('1',0)]}]));
});

test('an older greedy quote can still lock when home fills a row before the next stop',async()=>{
    const {itinerary,progress}=await api;
    const orders=new Map([[5,{...any,quantity:4950,acquired:0}],[6,{...hq,item_id:5057,quantity:1}]]);
    const home={world:'Home',stacks:Array.from({length:50},(_,i)=>({...stack(String(i+1),99),price:2}))};
    const extra={...stack('51',1),price:1},wanted={...stack('52',1,6),price:1};
    const stops=itinerary(orders,[home,{world:'Away',stacks:[extra,wanted]}]);
    assert.equal(stops[0].stacks.at(-1).end,4950);
    assert.deepEqual(stops[1].stacks.map(s=>s.key),['52']);
    assert.equal(progress(stops,orders,none)[1].stacks[0].canBuy,true);
    assert.equal(itinerary(orders,[home,{world:'Away',stacks:[extra]}]).length,1);
    assert.throws(()=>itinerary(orders,[home,{stacks:[extra,extra]}]),/Invalid stack/);
    assert.throws(()=>itinerary(row(6),[{stacks:[extra]}]),/Unexpected stack/);
});

test('changed or removed orders cannot be purchased even if a row id is reused',async()=>{
    const {itinerary,progress}=await api;
    const frozen=itinerary(row(),route);
    for(const live of [row(0),row(4,{hq:false}),row(4,{quantity:12}),row(4,{item_id:5057}),new Map()]){
        const s=progress(frozen,live,none)[0].stacks[0];
        assert.equal(s.canBuy,false);
        assert.equal(s.done,false);
        assert.equal(s.changed,true);
    }
    const unavailable=progress(frozen,row(),new Set([a]));
    assert.equal(unavailable[0].stacks[0].skipped,true);
    assert.equal(unavailable[1].stacks[0].canBuy,false,'unavailable is not a purchase');
});

test('reviews exclude exactly the physical listings already touched or marked unavailable',async()=>{
    const {itinerary,spent}=await api;
    const receipts=new Map(itinerary(row(),route).flatMap(s=>s.stacks.map(line=>[line.key,line])));
    assert.deepEqual(spent(receipts,row(1),none),[]);
    assert.deepEqual(spent(receipts,row(2),none),[a]);
    assert.deepEqual(spent(receipts,row(4),new Set(['12'])),['12',a]);
    assert.deepEqual(spent(receipts,row(5),none),[a,b]);
    assert.deepEqual(spent(receipts,row(1),none),[],'undo can restore supply');
    assert.deepEqual(spent(receipts,row(5,{item_id:5020}),none),[]);
});

test('only matching offline drafts can advance a trip and confirmed rows stay untouched',async()=>{
    const {withDrafts}=await api;
    const stored=row();
    const draft={body:{...any,acquired:3},expected:1,state:'queued',project:false};
    const queued=withDrafts(stored,[draft],false,true);
    assert.equal(queued.get(5).pending,true);
    assert.equal(queued.get(5).acquired,3);
    assert.equal(stored.get(5).acquired,1);
    for(const [batch,project=false,offline=true] of [
        [[draft],true],[[draft],false,false],[[draft,draft]],[[{...draft,expected:2}]],
        [[{...draft,body:{...draft.body,hq:true}}]],[[{...draft,state:'check'}]],[[{...draft,state:'changed'}]]
    ]){
        const live=withDrafts(stored,batch,project,offline);
        assert.equal(live.get(5).blocked,true);
        assert.equal(live.get(5).acquired,1);
    }
});

test('locked travel reviews keep receipts through cancellation, revalidation, adoption and undo',async t=>{
    const {mountTrip}=await api;
    // Supply the small subset of the trip templates the controller reads.
    // A deferred quote lets us change travel while confirmation is in flight.
    const el=(tag,textContent='')=>({
        tag,textContent,children:[],dataset:{},previousElementSibling:{},parentElement:{},
        get firstChild(){return this.children[0];},get lastChild(){return this.children.at(-1);},
        append(...nodes){this.children.push(...nodes);},replaceChildren(...nodes){this.children=nodes;},
        addEventListener(event,fn){this['on'+event]=fn;},contains(){return false;},
        focus(){},remove(){},after(){},replaceWith(){},setAttribute(){},removeAttribute(){}
    });
    const room=el(),panel=el(),submit=el();
    const one=(selector,root=panel)=>{
        const child=root[selector]??=el(selector);
        if(selector==='form'&&!child.children.length)child.append(el(),el(),el());
        if(selector==='#tc-trip-stack')child.content={firstElementChild:el()};
        return child;
    };
    const all=(selector,root)=>{
        const count={'.tc-gil':2,'.tc-trip-totals strong':2,'.tc-trip-actions button':4}[selector]||0;
        return root[selector]??=Array.from({length:count},()=>el());
    };
    for(const [key,value] of Object.entries({document:{importNode:()=>el()},addEventListener:()=>{},navigator:{onLine:true}})){
        const prior=Object.getOwnPropertyDescriptor(globalThis,key);
        Object.defineProperty(globalThis,key,{value,configurable:true});
        t.after(()=>{if(prior)Object.defineProperty(globalThis,key,prior);else delete globalThis[key];});
    }
    function card(key,price){
        const route=el(),table=el(),line=el();
        table.dataset.world='Home';
        line.dataset={row:'5',quantity:'3',price:String(price),stacks:key};
        table['tbody tr']=[line];
        route['.tc-stack-orders']=[table];
        one('.tc-route-totals strong',route).textContent=String(price*3);
        return route;
    }
    const runtime={instantiate:()=>panel,send:(node,key,value)=>{node[key]=value;},flush(){}};
    const adopted=[],requests=[],preview=one('.tc-trip-preview');
    let limit='dc',count=1,version='dc/1',price=80,book='first',use,delay,empty=false,access=true,holdCounts=false;
    function refresh(){
        if(holdCounts)return;
        version=(adopted.at(-1)||'dc')+'/'+count;
        session.update();
    }
    const session=mountTrip({one,all,el,runtime},{
        room,read:()=>access && {version,rows:row(count),project:false},editable:()=>true,blocked:()=>false,header(){},
        policy:()=>({limit}),reviewButton:()=>submit,adopt(policy){adopted.push(policy.limit);},
        refresh,
        async purchase(order,to){assert.equal(order.acquired,count);count=to;return 'saved';},
        async quote(skip,stamp,signal,proposed){
            requests.push([skip,stamp,proposed.limit]);
            if(delay)await delay.promise;
            if(empty)return {'details.tc-route':[]};
            const next=card(b,price);
            use=one('[data-lock-trip]',next);
            return {dataset:{book},'details.tc-route':[next]};
        }
    });
    const original=card(a,50);
    room.onclick({target:{closest:()=>({closest:()=>original})}});
    limit='world';
    session.travelChanged();
    await session.review();
    preview.children[2].onclick();
    assert.equal(preview.hidden,true);
    assert.deepEqual(adopted,[]);
    await session.review();
    const undo=all('.tc-trip-actions button',panel)[0];
    const target={closest:()=>({dataset:{stack:a}}),input:{valueAsNumber:2}};
    async function purchase(){
        one('.tc-trip-lines').onsubmit({preventDefault(){},target});
        await new Promise(resolve=>setImmediate(resolve));
    }
    const originalChoice=use;
    delay=Promise.withResolvers();
    const interrupted=use.onclick();
    holdCounts=true;
    await purchase();
    delay.resolve();
    await interrupted;
    delay=null;
    assert.equal(preview.hidden,false);
    assert.equal(preview.dataset.stale,'true');
    assert.match(preview.children[1].textContent,/out of date/);
    assert.equal(originalChoice.textContent,'Refresh proposal');
    assert.deepEqual(adopted,[],'a confirmation cannot complete over a purchase');
    assert.equal(originalChoice.disabled,true);
    const unconfirmed=requests.length;
    await originalChoice.onclick();
    assert.equal(requests.length,unconfirmed,'the old version cannot price the new counts');
    holdCounts=false;
    refresh();
    assert.equal(originalChoice.disabled,false);
    await originalChoice.onclick();
    assert.deepEqual(requests.at(-1),[[a],'dc/3','world']);
    assert.equal(preview.dataset.stale,undefined);
    assert.match(panel.message,/This proposal changed/);
    assert.deepEqual(adopted,[]);
    const refreshed=use;
    await undo.onclick();
    await purchase();
    assert.equal(preview.dataset.stale,'true');
    await refreshed.onclick();
    assert.deepEqual(adopted,[],'a stale click only refreshes even when undo and repurchase restore an identical quote');
    assert.notEqual(use,refreshed);
    const before=requests.length;
    await refreshed.onclick();
    assert.equal(requests.length,before,'a replaced confirmation cannot be replayed');
    price=90;
    await use.onclick();
    assert.deepEqual(adopted,[],'a changed price requires another confirmation');
    book='other world became cheaper';
    await use.onclick();
    assert.deepEqual(adopted,[],'a different listing changed even though the selected card stayed the same');
    await use.onclick();
    assert.deepEqual(adopted,['world']);
    assert.equal(panel.undoable,'ready');
    empty=true;
    await session.review();
    await undo.onclick();
    assert.equal(preview.dataset.stale,'true');
    assert.equal(preview.lastChild.textContent,'Refresh proposal','an empty comparison can be refreshed after undo');
    empty=false;
    const retry=preview.lastChild;
    await retry.onclick();
    assert.deepEqual(requests.at(-1),[[],'world/1','world'],'undo releases the original stack under the new policy');
    const current=use;
    await retry.onclick();
    assert.equal(use,current,'an old empty comparison cannot refresh a new one');
    delay=Promise.withResolvers();
    const pending=use.onclick();
    limit='scope';
    session.travelChanged();
    delay.resolve();
    await pending;
    assert.equal(preview.hidden,true);
    assert.deepEqual(adopted,['world'],'a late confirmation cannot adopt a newer draft');
    delay=null;
    await session.review();
    session.progress([{body:any,state:'queued',expected:1,project:false}],false);
    assert.equal(use.disabled,true);
    assert.equal(preview.dataset.stale,'true');
    const held=requests.length;
    await use.onclick();
    assert.equal(requests.length,held,'unsynced counts must block repricing');
    preview.children[2].onclick();
    session.progress([],false);
    assert.equal(preview.hidden,true,'cancel remains available while counts are pending');
    await session.review();
    assert.equal(requests.at(-1)[2],'scope','cancelling a stale review keeps the draft travel settings');
    await purchase();
    access=false;
    session.update();
    assert.equal(panel.hidden,true);
    assert.deepEqual(preview.children,[],'revocation clears even a stale comparison');
});
