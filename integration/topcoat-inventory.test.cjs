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

test('clearing the final material still renders a consented workshop quote and resets its batch', async t => {
    const endpoint='/market-beta/inventory/fc-crafting-analyzer?world=Siren&on-hand=1';
    const requests=[], quotes=[], events=[];
    const runtime='data:text/javascript;base64,'+Buffer.from(
        'export const snapshot=(...args)=>globalThis.workshopSnapshot(...args)'
    ).toString('base64');
    const source=readFileSync(join(__dirname,'../ultros/static/workspace-inventory.js'),'utf8')
        .replace("'./workspace-runtime.js'+new URL(import.meta.url).search", JSON.stringify(runtime));
    const {pricing}=await import('data:text/javascript;base64,'+Buffer.from(source).toString('base64'));
    const nodes={
        '#tc-stock-scan':{dataset:{endpoint},querySelector:key=>nodes[key]},
        '#tc-stock-results':{replaceChildren:quote=>quotes.push(quote)},
        '#tc-stock-note':{}, '[data-stock-open]':{after(){}},
    };
    let stock='{"5111":2}', consent=false;
    for(const [key,value] of Object.entries({
        document:{querySelector:key=>nodes[key],createElement:()=>Object.assign(new EventTarget(),{dataset:{}})},
        addEventListener(){},localStorage:{getItem:()=>stock},sessionStorage:{getItem:()=>consent?'1':null},
        workshopSnapshot(name,url,body){
            requests.push([name,url,JSON.parse(body)]);
            const quote={querySelector:()=>null,dispatchEvent:e=>events.push(e.type)};
            return {querySelector:key=>key==='#tc-results'?quote:null};
        },
    })){
        const saved=Object.getOwnPropertyDescriptor(globalThis,key);
        Object.defineProperty(globalThis,key,{value,configurable:true});
        t.after(()=>saved?Object.defineProperty(globalThis,key,saved):delete globalThis[key]);
    }
    const visit=async()=>{
        const life=new AbortController();
        pricing(life.signal);
        await new Promise(resolve=>setImmediate(resolve));
        life.abort();
    };
    await visit();
    assert.deepEqual(requests,[]);
    consent=true;
    await visit();
    stock='{}';
    await visit();
    assert.deepEqual(requests,[['tc-pricing',endpoint,{5111:2}],['tc-pricing',endpoint,{}]]);
    assert.equal(quotes.length,2);
    assert.deepEqual(events,['ultros:offers','ultros:offers']);
});
