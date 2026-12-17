const {test}=require('node:test');
const assert=require('node:assert/strict');
const {readFileSync}=require('node:fs');
const source=readFileSync(require.resolve('../ultros/static/workspace-guest-alerts.js'),'utf8');
const guest=import('data:text/javascript;base64,'+Buffer.from(source).toString('base64'));

const worldData=[
    {id:1,name:'North-America',datacenters:[{id:4,name:'Aether',worlds:[{id:63,name:'Gilgamesh'},{id:79,name:'Cactuar'}]},
        {id:5,name:'Primal',worlds:[{id:64,name:'Leviathan'}]}]},
    {id:2,name:'Europe',datacenters:[{id:6,name:'Chaos',worlds:[{id:21,name:'Moogle'}]}]}
];
const base={enabled:true,item_id:5057,hq_only:false,world_selector:{World:63},price_threshold:1200,cooldown_seconds:60};
const offer=(id,price,world_id=63,hq=false)=>[{id,item_id:5057,world_id,hq,price_per_unit:price},{}];
const event={item_id:5057,listings:[offer(1,1100),offer(2,1200,63,true),offer(3,600,79),offer(4,500,64),offer(5,400,21)]};
test('guest matching uses the cheapest listing in the selected scope, including exact thresholds',async()=>{
    const {marketIndex,bestMatch}=await guest;
    const {worlds}=marketIndex(worldData);
    for(const [scope,expect] of [[{World:63},1],[{Datacenter:4},3],[{Region:1},4],[{Region:2},5],[{World:100},undefined]]){
        assert.equal(bestMatch({...base,world_selector:scope},event,worlds,0)?.id,expect);
    }
    assert.equal(bestMatch({...base,hq_only:true},event,worlds,0).id,2);
    assert.equal(bestMatch({...base,hq_only:true,price_threshold:1199},event,worlds,0),undefined);
});
test('guest matching fails closed on unknown scopes, wrong items, disabled rules and cooldown',async()=>{
    const {marketIndex,bestMatch}=await guest;
    const {worlds}=marketIndex(worldData);
    const recent={...base,last_fired_at:new Date(0).toISOString()};
    for(const patch of [{enabled:false},{item_id:42},{world_selector:{}},{world_selector:{World:null}},{world_selector:{Bad:1}},recent]){
        assert.equal(bestMatch({...base,...patch},event,worlds,59999),undefined);
    }
    assert.equal(bestMatch(recent,event,worlds,60000).id,1);
    assert.equal(bestMatch(base,{...event,listings:[offer(3,100,999)]},worlds,0),undefined);
});

test('account median previews use usable same-quality samples and round the inclusive cap down',async()=>{
    const js=readFileSync(require.resolve('../ultros/static/workspace-alerts.js'),'utf8');
    const {medianPreview}=await import('data:text/javascript;base64,'+Buffer.from(js).toString('base64'));
    const nq={hq:false,p50_30d:101,confidence_band:'unknown',cleaned_sample_size_30d:10};
    const hq={...nq,hq:true,p50_30d:500};
    assert.deepEqual(medianPreview([nq,hq],false,30,10),{median:101,cap:70});
    assert.deepEqual(medianPreview([nq,hq],true,30,10),{median:500,cap:350});
    assert.equal(medianPreview([nq],true,30,10),undefined);
    for(const patch of [{p50_30d:0},{confidence_band:'unusable'},{cleaned_sample_size_30d:9}]){
        assert.equal(medianPreview([nq,{...hq,...patch}],true,30,10),undefined);
    }
});
