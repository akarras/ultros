'use strict';
const assert=require('node:assert/strict');
const {test}=require('node:test');
const {readFileSync}=require('node:fs');
const api=import('data:text/javascript;base64,'+
    readFileSync(require.resolve('../ultros/static/workspace-lists.js')).toString('base64'));

test('row edits distinguish zero from cleared targets and preserve every i64 digit',async()=>{
    const {rowEditPayload}=await api;
    const row={id:15,hq:false,quantity:10,acquired:17};
    for(const [value,wire] of [['','null'],['0','0'],['0050','50'],['2147483648','2147483648'],
        ['9007199254740993','9007199254740993'],['9223372036854775807','9223372036854775807']]){
        assert.equal(rowEditPayload(row,value),'{"id":15,"hq":false,"quantity":10,"acquired":17,"target_price":'+wire+'}');
    }
    for(const value of ['-1','1.5','1e3','9223372036854775808','1,"quantity":99']){
        assert.equal(rowEditPayload(row,value),null);
    }
});
