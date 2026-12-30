const assert = require('node:assert/strict');

// Run only with test-auth, against the disposable list owned by topcoat.cjs.
module.exports = async function exercisePicker(tab,visit,world,id) {
    const list = () => tab.evaluate(async id=>(await (await fetch('/api/v1/list/'+id)).json())[1],id);
    const button = '#tc-add-form button:enabled';
    const open = async selector => {
        await tab.waitForSelector(selector);
        await tab.click(selector);
        await tab.waitForSelector(button,{visible:true});
        assert.equal(await tab.$eval('#tc-add-form select',n=>n.value),String(id));
    };
    const dismiss = async () => {
        await tab.keyboard.press('Escape');
        await tab.waitForSelector('#tc-add[open]',{hidden:true});
    };
    const before = await list();
    const rejected = await tab.evaluate(async id=>(await fetch('/api/v1/list/'+id+'/add/items?viewer=12345',{
        method:'POST',headers:{'Content-Type':'application/json'},
        body:JSON.stringify([{id:0,list_id:id,item_id:5057,hq:null,quantity:1,acquired:0}])
    })).status,id);
    assert.equal(rejected,400);
    await visit('/currency-exchange/25?world='+world+'&show=all');
    await open('#tc-exchange-results tbody .tc-list-pick');
    assert.deepEqual(await tab.$eval('#tc-add-form [name=quantity]',input=>
        [0,1,1000000,2147483647,2147483648].map(value=>{
            input.valueAsNumber=value;
            return input.checkValidity();
        })),[false,true,true,true,false]);
    await dismiss();
    await visit('/recipe-analyzer/'+world+'?rank=price');
    if (await tab.$('#tc-trades tbody th')) {
        await open('#tc-trades tbody .tc-list-pick');
        assert.ok(await tab.$eval('#tc-inspect',p=>p.hidden));
        const expected = await tab.$eval('#tc-trades th[data-list-item]',th=>th.dataset.listQuality);
        assert.equal(await tab.$eval('#tc-add-form [name=quality]',n=>n.value),
            expected==='plain'?'':expected.split('-')[0]);
        await dismiss();
        assert.equal(new URL(tab.url()).searchParams.get('rank'),'price');
    }
    await visit('/scrip-sources/'+world+'?job=Blacksmith&crystals=1');
    if (await tab.$('#tc-trades tbody th')) {
        const batch = '#tc-trades tbody .tc-list-batch';
        const amounts = await tab.$eval(batch,n=>JSON.parse(n.dataset.listItems).map(row=>row[1]));
        await open(batch);
        const edit = (selector,value) => tab.$eval(selector,(n,v)=>{
            n.valueAsNumber = v;
            n.dispatchEvent(new Event('input',{bubbles:true}));
        },value);
        const quantities = () => tab.$$eval('.tc-add-row [type=number]',ns=>ns.map(n=>n.valueAsNumber));
        await edit('#tc-add-form [name=crafts]',3);
        assert.deepEqual(await quantities(),amounts.map(n=>n*3));
        await edit('.tc-add-row [type=number]',7);
        await edit('#tc-add-form [name=crafts]',2);
        assert.deepEqual(await quantities(),amounts.map((n,i)=>i===0?7:n*2));
        await dismiss();
    }
    await visit('/items?world='+world);
    await open('#tc-explorer .tc-list-pick');
    const localKey = await tab.$eval('.tc-tools',(n,id)=>'ultros.listdoc.v1.'+n.dataset.viewer+'.'+id,id);
    await tab.evaluate(key=>{ if(localStorage.getItem(key)!==null) throw Error('Expected fresh list');
        localStorage.setItem(key,'fixture');
    },localKey);
    try {
        await tab.click(button);
        await tab.waitForSelector('#tc-add-status a');
        assert.match(await tab.$eval('#tc-add-status a',n=>n.textContent),/sync/);
        await dismiss();
        await tab.click('#tc-explorer .tc-list-pick');
        await tab.waitForFunction(()=>document.querySelector('#tc-add-status').textContent!=='Loading your lists…');
        assert.ok(!await tab.$eval('#tc-add-form [name=destination]',(n,id)=>
            !n.closest('form').hidden && [...n.options].some(opt=>opt.value===String(id)),id));
        await dismiss();
    } finally { await tab.evaluate(key=>localStorage.removeItem(key),localKey); }
    assert.deepEqual(await list(),before);
    const desktop = tab.viewport();
    await tab.setViewport({width:320,height:750,isMobile:true,hasTouch:true});
    await visit('/recipe/43?market='+world+'&batches=5');
    const ingredients = await tab.$$eval('th[data-list-item]',cells=>cells.map(cell=>({
        id:+cell.dataset.listItem, quantity:+cell.dataset.listQuantity
    })));
    assert.ok(ingredients.length >= 2);
    await open('.tc-list-batch');
    assert.equal(await tab.$('#tc-add-form [name=crafts]'),null);
    assert.deepEqual(await tab.$$eval('.tc-add-row [type=number]',ns=>ns.map(n=>n.valueAsNumber)),
        ingredients.map(row=>row.quantity));
    assert.ok(await tab.$eval('#tc-add',el=>el.scrollWidth<=el.clientWidth+1));
    await tab.$$eval('.tc-add-row [type=checkbox]',nodes=>nodes.forEach(n=>n.click()));
    assert.equal(await tab.$(button),null);
    await tab.click('.tc-add-row [type=checkbox]');
    assert.ok(await tab.$$eval('.tc-add-row',rows=>rows.every((row,index)=>
        [...row.querySelectorAll('input[type=number],select')].every(control=>control.disabled===(index!==0)))),
        'Repeated row templates must have independent signals');
    await tab.$eval('.tc-add-row [type=number]',n=>n.value='7');
    await tab.select('.tc-add-row select','nq');
    await tab.click(button);
    await tab.waitForSelector('#tc-add-status a');
    assert.match(await tab.$eval('#tc-add-status',n=>n.textContent),/Added 1 item\./);
    const after = await list();
    assert.equal(after.length,before.length+1);
    assert.ok(after.some(r=>r.item_id===ingredients[0].id && r.quantity===7 && r.hq===false));
    await dismiss();
    await open('.tc-list-pick');
    assert.ok(await tab.$eval('#tc-add-form',f=>!f.elements.quantity.disabled && f.querySelector('#tc-batch').disabled &&
        f.elements['local-name'].disabled && !f.elements['local-name'].required));
    assert.equal(await tab.$eval('#tc-add-form [name=quantity]',n=>n.valueAsNumber),ingredients[0].quantity);
    await dismiss();
    await tab.setViewport(desktop);
    await visit('/items/jobset/SAM/set/770?market='+world);
    await open('.tc-list-batch');
    assert.ok(await tab.$$eval('.tc-add-row',rows=>rows.length>1));
    await dismiss();
};
