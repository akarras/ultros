// Run with node --test integration/topcoat-worlds.test.cjs
'use strict';
const {test}=require('node:test');
const assert=require('node:assert/strict');
const {readFileSync}=require('node:fs');
const source=readFileSync(require('node:path').join(__dirname,'../ultros/static/workspace-worlds.js'));
const picker=import('data:text/javascript;base64,'+source.toString('base64'));

const areas=[
    {id:1,name:'North-America',datacenters:[
        {id:1,name:'Aether',worlds:[{id:63,name:'Gilgamesh'},{id:71,name:'Cactuar'}]},
        {id:2,name:'Primal',worlds:[{id:35,name:'Famfrit'}]}
    ]},
    {id:2,name:'Europe',datacenters:[{id:3,name:'Chaos',worlds:[{id:80,name:'Ragnarok'}]}]},
    {id:3,name:'한국',datacenters:[{id:4,name:'한국',worlds:[{id:84,name:'초코보'}]}]}
];

test('world tools only offer allowed worlds and keep both parents for context',async()=>{
    const {places}=await picker;
    const {choices,regions}=places(areas,['','Cactuar','Cactuar']);
    assert.deepEqual(choices.map(p=>p.value),['Cactuar']);
    assert.equal(regions.length,1);
    assert.equal(regions[0].children.length,1);
    assert.deepEqual(choices[0].parents.map(p=>p.label),['North America','Aether']);
    assert.ok(choices[0].parents.every(p=>!p.value));
});

test('search keeps region and DC filters, skips the selling world and ranks exact names first',async()=>{
    const {places,matches}=await picker;
    const {choices}=places(areas,['Aether','North-America','Cactuar','Famfrit','Ragnarok','초코보']);
    const search=q=>matches(choices,q).map(c=>c.value);
    assert.deepEqual(search('  ＡｅＴｈ '),['Aether','Cactuar']);
    assert.deepEqual(search('NA'),['North-America','Aether','Cactuar','Famfrit']);
    assert.deepEqual(search('North America'),search('north-america'));
    assert.deepEqual(search('EU'),['Ragnarok']);
    assert.deepEqual(search('한국'),['초코보']);
    assert.deepEqual(search('GILGAMESH'),[]);
    assert.deepEqual(search('  '),[]);
});

test('online and local list IDs retain their original scope and exact form representation',async()=>{
    const {places}=await picker;
    for(const selected of [
        ['Region-1','Datacenter-1','World-63'],
        ['{"Region":1}','{"Datacenter":1}','{"World":63}']
    ]){
        const {choices}=places(areas,selected);
        assert.deepEqual(choices.map(p=>[p.value,p.name]),[
            [selected[0],'North-America'],[selected[1],'Aether'],[selected[2],'Gilgamesh']
        ]);
    }
});

test('a region and DC sharing a name stay distinct only for typed selectors',async()=>{
    const {places}=await picker;
    assert.equal(places(areas,['한국','한국']).choices.length,1);
    const {choices}=places(areas,['Region-3','Datacenter-4','World-84']);
    assert.deepEqual(choices.map(p=>p.level),[0,1,2]);
});

test('chart comparisons can expose one level without synthesizing other scopes',async()=>{
    const {places}=await picker;
    for(const [value,depth] of [['North-America',0],['Primal',1],['Ragnarok',2]]){
        const {regions,choices}=places(areas,[value,'invalid']);
        assert.equal(choices.length,1);
        assert.equal(choices[0].parents.length,depth);
        assert.equal(choices[0].children.length,0);
        assert.equal(regions.length,1);
    }
});
