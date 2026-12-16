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
    for(const change of [{id:16},{list_id:'32'},{quantity:-1},{quantity:6},{acquired:2},
        {acquired:1.5},{acquired:null},{acquired:14},{item_id:2147483648},{hq:'true'}]){
        assert.equal(parse({...draft,body:{...body,...change}}),null);
    }
    assert.deepEqual(parse({...draft,body:{...body,target_price:1}}).body,body);
    for(const state of ['locked','changed','check','queued'])assert.equal(parse({...draft,state}).state,state);
    assert.equal(parse({...draft,state:'other'}),null);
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
