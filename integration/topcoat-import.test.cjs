'use strict';
const {test}=require('node:test');
const assert=require('node:assert/strict');
const {readFileSync}=require('node:fs');
const load=import('data:text/javascript;base64,'+readFileSync(
    require.resolve('../ultros/static/workspace-import.js')).toString('base64'));

test('MakePlace uses the same original furniture and dyes as the classic example',async()=>{
    const {parse}=await load;
    const example=readFileSync(require.resolve('../ultros-frontend/ultros-ui-lists/src/components/make_place_importer.rs'),'utf8')
        .split('const TEST_DATA: &str = r#"')[1].split('"#;')[0];
    const {rows,skipped}=parse(example);
    assert.ok(skipped>0);
    assert.equal(rows.find(r=>r.name==='Eastern Indoor Pond').quantity,2);
    assert.equal(rows.find(r=>r.name==='Ruby Red').quantity,7);
    assert.ok(rows.every(row=>!row.name.includes('(')));
});
test('Japanese dye names keep their internal colon and merge with English aliases',async()=>{
    const {parse,combine}=await load;
    const dye={id:30116,name:'カララント:ルビーレッド'};
    const {rows}=parse(dye.name+': 3\nRuby Red: 2');
    assert.deepEqual(rows,[{name:dye.name,quantity:3},{name:'Ruby Red',quantity:2}]);
    assert.deepEqual(combine(rows,[dye,dye]),[{...dye,quantity:5}]);
    assert.throws(()=>parse(dye.name+': -3'));
});
test('MakePlace confirms NQ even for HQ-capable items and keeps edited quantities',async()=>{
    const {parse,combine,confirmedRow}=await load;
    const {rows}=parse('Iron Ingot: 3');
    const [item]=combine(rows,[{id:5057,name:'Iron Ingot',canHq:true}]);
    const qty={valueAsNumber:item.quantity};
    assert.deepEqual(confirmedRow({item,qty}),{
        id:0,list_id:0,item_id:5057,quantity:3,acquired:0,hq:false,target_price:null
    });
    qty.valueAsNumber=5;
    assert.equal(confirmedRow({item,qty}).quantity,5);
});
test('imports validate quantities, merge aliases, and never guess at missing items',async()=>{
    const {parse,combine}=await load;
    for(const raw of ['','Iron','Ingot: 0','Ingot: -1','Ingot: 1.5','Ingot: 3x','Ingot: 2147483648',
        'Ingot: 2147483647\nIngot: 1','Furniture (With Dye)\nWall (Blue): 1',
        Array.from({length:513},(_,i)=>i+': 3').join('\n')])assert.throws(()=>parse(raw));
    const {rows}=parse('Ruby Red: 4\r\nruby red: 2\nRuby Red Dye: 1');
    assert.deepEqual(rows,[{name:'Ruby Red',quantity:6},{name:'Ruby Red Dye',quantity:1}]);
    const dye={id:30116,name:'Ruby Red Dye'};
    assert.deepEqual(combine(rows,[dye,dye]),[{...dye,quantity:7}]);
    assert.throws(()=>combine(rows,[dye,null]),/Ruby Red Dye/);
    assert.throws(()=>combine(rows,[dye]));
});
