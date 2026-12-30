'use strict';
const assert=require('node:assert/strict');
const {test}=require('node:test');
const {readFileSync}=require('node:fs');
const api=import('data:text/javascript;base64,'+
    readFileSync(require.resolve('../ultros/static/workspace-progress.js')).toString('base64'));
const viewer='351992040113289188';
const key='ultros.shopping-progress.v1.'+viewer+'.32.15.'+'1'.repeat(32);
const body={id:15,list_id:32,item_id:5057,hq:null,quantity:12,acquired:7};
const draft={expected:2,state:'queued',body};
const entry={list:{id:32},permission:'Write'};
const row={...body,acquired:2,target_price:400};

test('progress is scoped to the exact viewer, list and row before leaving storage',async()=>{
    const {parseDraft}=await api;
    const parse=(value,who=viewer,k=key)=>parseDraft(k,JSON.stringify(value),who);
    assert.deepEqual(parse(draft).body,body);
    assert.equal(parse(draft).project,false,'Older counts only apply to shopping lists');
    assert.equal(parse({...draft,project:true}).project,true);
    assert.equal(parse({...draft,project:'false'}),null);
    assert.equal(parse(draft,'351992040113289189'),null);
    assert.equal(parse(draft,viewer,key+'.more'),null);
    assert.equal(parse(draft,viewer,key.replace('.32.15.','.33.15.')),null);
    assert.equal(parse(draft,viewer,key.replace('.32.15.','.32.16.')),null);
    assert.equal(parseDraft(key,'{',viewer),null);
    for(const change of [{id:16},{list_id:'32'},{quantity:-1},{quantity:0},{acquired:2},
        {acquired:1.5},{acquired:null},{acquired:-1},{acquired:2147483648},{item_id:2147483648},{hq:'true'}]){
        assert.equal(parse({...draft,body:{...body,...change}}),null);
    }
    assert.deepEqual(parse({...draft,body:{...body,target_price:1}}).body,body);
    for(const state of ['locked','changed','check','queued'])assert.equal(parse({...draft,state}).state,state);
    assert.equal(parse({...draft,state:'other'}),null);
});

test('surplus survives offline edits without relaxing order and count checks',async()=>{
    const {parseDraft,decision}=await api;
    for(const project of [true,false]){
        const parse=(expected,acquired)=>parseDraft(key,JSON.stringify({
            ...draft,project,expected,body:{...body,acquired}
        }),viewer);
        for(const [expected,acquired] of [[2,14],[14,0],[14,2147483647]]){
            const saved=parse(expected,acquired);
            assert.equal(saved.project,project);
            assert.equal(saved.body.quantity,12);
            const current={...row,acquired:expected};
            assert.equal(decision(saved,entry,current),'ready');
            assert.equal(decision(saved,entry,{...current,quantity:13}),'changed');
            assert.equal(decision(saved,entry,{...current,acquired:15}),'changed');
            assert.equal(decision(saved,entry,{...current,acquired}),'saved');
        }
        assert.equal(parse(14,14),null);
        assert.equal(parse(2147483648,0),null);
    }
});

test('a fresh permission and matching row are required for each retry',async()=>{
    const {decision}=await api;
    for(const permission of ['None','Read','Admin',undefined]) {
        assert.equal(decision(draft,{...entry,permission},row),'locked');
    }
    assert.equal(decision(draft,{list:{id:33},permission:'Owner'},row),'locked');
    assert.equal(decision(draft,entry,null),'changed');
    for(const change of [{id:7},{list_id:31},{item_id:5150},{quantity:11},{hq:true},{hq:false},{acquired:4}]) {
        assert.equal(decision(draft,entry,{...row,...change}),'changed');
    }
    assert.equal(decision(draft,entry,row),'ready');
    assert.equal(decision(draft,{...entry,permission:'Owner'},{...row,target_price:600}),'ready');
    assert.equal(decision({...draft,state:'check'},entry,row),'check');
    assert.equal(decision({...draft,state:'locked'},entry,row),'check');
    assert.equal(decision({...draft,state:'changed'},entry,row),'changed');
    for(const state of ['queued','locked','check','changed']){
        assert.equal(decision({...draft,state},entry,{...row,acquired:7}),'saved');
    }
});

// Exercise the real reconnect queue with two tabs sharing the same scoped keys.
async function reconnect(t,respond,second=false){
    const {enableProgress}=await api;
    const other=key.replace('.15.','.16.');
    const saved={
        [key]:JSON.stringify(draft),
        getItem(k){return this[k]??null;},
        setItem(k,v){this[k]=v;},
        removeItem(k){delete this[k];}
    };
    if(second)saved[other]=JSON.stringify({...draft,body:{...body,id:16}});
    const room=Object.assign(new EventTarget(),{dataset:{},before(){}});
    const control=()=>Object.assign(new EventTarget(),{remove(){},append(){},replaceChildren(){},setAttribute(){}});
    const banner=Object.assign(control(),{children:[{},control(),control()],contains:()=>false});
    const doc=Object.assign(new EventTarget(),{importNode:()=>banner});
    const events=new EventTarget(),requests=[];
    const globals={document:doc,navigator:{onLine:true},localStorage:saved,
        addEventListener:events.addEventListener.bind(events),location:{href:'https://ultros.invalid/list/32'},
        fetch:async (url,options)=>{
            requests.push([url,options]);
            return respond({saved,post:options.method==='POST'});
        }};
    for(const [name,value] of Object.entries(globals)){
        const original=Object.getOwnPropertyDescriptor(globalThis,name);
        Object.defineProperty(globalThis,name,{value,configurable:true});
        t.after(()=>original?Object.defineProperty(globalThis,name,original):delete globalThis[name]);
    }
    const nodes={'#tc-list-room':room,'#tc-progress-panel':{content:{}},'#tc-list-watch':{dataset:{editable:'true'}}};
    const runtime={flush(){},instantiate:()=>({dataset:{},firstElementChild:{},
        lastElementChild:{children:Array.from({length:5},control)}})};
    const queue=enableProgress({one:k=>nodes[k],all:()=>[],el:control,link:control,pendingLocalEdits:()=>()=>false},
        viewer,'32',runtime);
    await new Promise(resolve=>setImmediate(resolve));
    return {room,banner,saved,other,requests,events,queue,nodes};
}

test('padded progress counts clear after saving without replacing newer edits',async t=>{
    const {queue,nodes,saved}=await reconnect(t,()=>({ok:true,json:async()=>[entry,[body]]}));
    const form={classList:{contains:()=>false}};
    const input=nodes['input[type=number]']=Object.assign(new EventTarget(),{
        defaultValue:'2',value:'007',valueAsNumber:7,dataset:{}
    });
    nodes.output={};
    queue.confirm(form,body);
    assert.equal(input.value,'7');
    assert.equal(input.defaultValue,'7');
    input.value='008';
    input.valueAsNumber=8;
    queue.confirm(form,body);
    assert.equal(input.value,'008','A newer edit must survive a late acknowledgement');
    navigator.onLine=false;
    assert.equal(queue.offline(form,{...body,acquired:8}),true);
    assert.equal(input.value,'7','A queued count must not keep the form dirty');
    const queued=Object.keys(saved).find(k=>k.startsWith('ultros.shopping-progress.'));
    assert.equal(JSON.parse(saved[queued]).body.acquired,8);
});

for(const failure of [
    {status:400,json:async()=>({ApiError:{BadRequest:'signed-in account changed; reload to continue'}})},
    {status:0,type:'opaqueredirect'}
]){
    test('a session change during reconnect locks the entire queue, HTTP '+failure.status,async t=>{
        const {saved,other,room,banner,requests}=await reconnect(t,()=>failure,true);
        assert.equal(requests.length,1);
        assert.equal(requests[0][1].redirect,'manual');
        assert.equal(JSON.parse(saved[key]).state,'locked');
        assert.equal(JSON.parse(saved[other]).state,'locked');
        assert.equal(room.dataset.accessLost,'session');
        assert.equal(room.hidden,true);
        assert.equal(banner.hidden,true);
    });
}

test('a write denial cannot leave the rest of the batch ready for automatic replay',async t=>{
    const {saved,other,requests,events}=await reconnect(t,({post})=>post?{status:403}:
        {ok:true,json:async()=>[entry,[row,{...row,id:16}]]},true);
    assert.equal(JSON.parse(saved[key]).state,'locked');
    assert.equal(JSON.parse(saved[other]).state,'locked');
    events.dispatchEvent(new Event('online'));
    await new Promise(resolve=>setImmediate(resolve));
    assert.equal(requests.filter(([,opts])=>opts.method==='POST').length,1);
});

test('a denied write preserves concurrent conflicts and other lists',async t=>{
    const pending=key.replace('.15.','.16.');
    const conflict=key.replace('.15.','.17.');
    const elsewhere=key.replace('.32.','.33.');
    const {saved}=await reconnect(t,({saved,post})=>{
        if(!post)return {ok:true,json:async()=>[entry,[row]]};
        saved[pending]=JSON.stringify({...draft,body:{...body,id:16}});
        saved[conflict]=JSON.stringify({...draft,state:'changed',body:{...body,id:17}});
        saved[elsewhere]=JSON.stringify({...draft,body:{...body,list_id:33}});
        return {status:403};
    });
    assert.equal(JSON.parse(saved[pending]).state,'locked');
    assert.equal(JSON.parse(saved[conflict]).state,'changed');
    assert.equal(JSON.parse(saved[elsewhere]).state,'queued');
});

for(const added of [false,true]){
    test('revocation locks a count '+(added?'added':'edited')+' in another tab during the access check',async t=>{
        const target=added?key.replace('.15.','.16.'):key;
        const updated={...body,id:added?16:15,acquired:8};
        let permission='Read';
        const {saved,requests,events,banner}=await reconnect(t,({saved,post})=>{
            if(post)return {ok:true,json:async()=>null};
            if(permission==='Read'){
                saved[target]=JSON.stringify({...draft,body:updated});
            }
            return {ok:true,json:async()=>[{...entry,permission},[row,{...row,id:16}]]};
        });
        assert.equal(JSON.parse(saved[target]).state,'locked');
        assert.deepEqual(JSON.parse(saved[target]).body,updated);

        // Live refresh is paused. Regaining write access alone must never
        // cause the other tab's pending count to be sent.
        permission='Write';
        let retry;
        banner.children[1].append=node=>{if(node.type==='button')retry=node;};
        events.dispatchEvent(new Event('online'));
        await new Promise(resolve=>setImmediate(resolve));
        const posts=()=>requests.filter(([,opts])=>opts.method==='POST').map(([,opts])=>JSON.parse(opts.body));
        assert.equal(requests.length,2);
        assert.deepEqual(posts(),[]);
        assert.equal(JSON.parse(saved[target]).state,'locked');
        retry.dispatchEvent(new Event('click'));
        await new Promise(resolve=>setImmediate(resolve));
        assert.deepEqual(posts(),added?[body,updated]:[updated]);
        assert.equal(saved[target],undefined);
    });
}

test('a conflicting count added while the access read is pending prevents automatic writes',async t=>{
    const duplicate=key.replace(/1{32}$/,'2'.repeat(32));
    const {saved,requests}=await reconnect(t,({saved,post})=>{
        if(post)return {ok:true,json:async()=>null};
        saved[duplicate]=JSON.stringify({...draft,body:{...body,acquired:8}});
        return {ok:true,json:async()=>[entry,[row]]};
    });
    assert.equal(requests.length,1);
    assert.equal(JSON.parse(saved[key]).state,'changed');
    assert.equal(JSON.parse(saved[duplicate]).body.acquired,8);
});
