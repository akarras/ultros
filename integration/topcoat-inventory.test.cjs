const assert = require('node:assert/strict');
const {test} = require('node:test');
const {readFileSync} = require('node:fs');
const {join} = require('node:path');
const api = import('data:text/javascript;base64,'+
    readFileSync(join(__dirname,'../ultros/static/workspace-inventory.js')).toString('base64'));

test('the on-hand editor accepts existing counts and protects malformed storage', async () => {
    const {counts}=await api;
    assert.deepEqual(counts(null),{});
    assert.deepEqual(counts('{"5111":8,"5057":0}'),{5111:8});
    for(const bad of ['','{','[]','false','null','{"5":1.1}','{"1":-1}','{"-7":1}','{"__proto__":1}',
        '{"9000000000":8}','{"7":2147483648}','{"3":true}','{"3":"1"}']) {
        assert.throws(()=>counts(bad),bad);
    }
});

test('editing stock preserves unrelated changes and detects same-material conflicts',async()=>{
    const {mergeChanges}=await api;
    const before={5111:4,5057:3};
    const changes=new Map([['5111',2]]);
    assert.deepEqual(mergeChanges({5111:4,5057:5},before,changes),{5111:2,5057:5});
    assert.deepEqual(mergeChanges({5111:2},before,changes),{5111:2});
    assert.equal(mergeChanges({5111:3},before,changes),null);
    assert.equal(mergeChanges({},before,changes),null);
    assert.deepEqual(mergeChanges(before,before,new Map([['5111',0]])),{5057:3});
    assert.deepEqual(before,{5111:4,5057:3});
});
