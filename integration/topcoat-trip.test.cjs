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
