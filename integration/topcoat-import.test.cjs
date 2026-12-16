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
