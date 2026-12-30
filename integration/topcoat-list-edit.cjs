const assert = require('node:assert/strict');
const reveal = require('./topcoat-reveal.cjs');
module.exports = async function checkList(tab,visit,id) {
    const original = tab.viewport();
    const go = async selector => {
        // Keep clear of the bar fixed to the bottom of a phone.
        await tab.$eval(selector,node=>node.scrollIntoView({block:'center'}));
        await require('./topcoat-follow.cjs').landed(tab,()=>tab.click(selector),selector);
    };
    const save = '#tc-adjust-form button[type=submit]';
    const rowButton = 'button.tc-edit-row[data-item="5057"]';
    const open = async () => {
        await tab.waitForSelector(rowButton+':not([hidden])');
        await reveal(tab,rowButton);
        await tab.waitForSelector(rowButton,{visible:true});
        await tab.$eval(rowButton,node=>node.scrollIntoView({block:'center'}));
        await tab.click(rowButton);
        await tab.waitForSelector(save,{visible:true});
    };
    const list = () => tab.evaluate(async id=>(await (await fetch('/api/v1/list/'+id)).json())[1],id);
    const item = async ()=>(await list()).find(r=>r.item_id===5057);
    const setValues = async (requested,got,goal,hq) => {
        await tab.$eval('#tc-adjust-form',(f,{requested,got,goal,hq})=>{
            f.elements.quantity.value = requested;
            f.elements.quantity.dispatchEvent(new Event('input'));
            f.elements.acquired.value = got;
            f.elements.target.value = goal;
            f.elements.quality.value = hq;
        },{requested,got,goal,hq});
    };
    await tab.setViewport({width:320,height:760,isMobile:true,hasTouch:true});
    await visit('/list/'+id+'?buy=true&q=Iron+Ingot');
    const found = '#tc-item-matches th[data-list-item="5057"] .tc-list-pick';
    await tab.waitForSelector(found,{visible:true});
    const previous = await item();
    await tab.click(found);
    await tab.waitForSelector('#tc-add-form button:enabled',{visible:true});
    assert.equal(await tab.$eval('#tc-add-form [name=destination]',n=>+n.value),id);
    await go('#tc-add-form button');
    assert.equal((await item()).quantity,(previous?.quantity||0)+1);
    assert.equal(new URL(tab.url()).searchParams.get('q'), null);
    assert.equal(new URL(tab.url()).searchParams.get('buy'), null);

    await open();
    assert.ok(await tab.$eval('#tc-adjust',d=>d.scrollWidth<=d.clientWidth+1));
    for (const goal of ['0','9223372036854775807']) {
        await setValues(15,16,goal,'');
        await go(save);
        await open();
        assert.equal(await tab.$eval('#tc-adjust input[name=target]',n=>n.value),goal);
    }
    await setValues(15,16,'375','nq');
    assert.ok(await tab.$eval('#tc-adjust-form',form=>form.checkValidity()));
    await go(save);
    const changed = await item();
    assert.deepEqual([changed.quantity,changed.acquired,changed.target_price,changed.hq],[15,16,375,false]);
    const row = '#tc-line-'+changed.id;
    const shortcut = row+' .tc-count-shortcut';
    await tab.waitForSelector(shortcut,{visible:true});
    assert.equal(await tab.$eval(shortcut,n=>n.textContent),'Reset');
    assert.equal(await tab.$eval(row+' .tc-progress input',n=>n.value),'16');
    await tab.$eval(shortcut,n=>n.click());
    assert.equal(await tab.$eval(row+' .tc-progress input',n=>n.value),'0');
    await tab.$eval(shortcut,n=>n.click());
    assert.equal(await tab.$eval(row+' .tc-progress input',n=>n.value),'16');
    assert.match(await tab.$eval(row+' .tc-target',node=>node.textContent),/375/);
    const history = new URL(await tab.$eval(row+' .tc-target-chart',a=>a.href));
    const itemUrl = new URL(await tab.$eval(row+' th a',a=>a.href));
    assert.equal(history.pathname,itemUrl.pathname);
    assert.deepEqual(Object.fromEntries(history.searchParams),{view:'overlay',goal:'375',quality:'nq'});
    assert.equal(history.hash,'#market-history');
    await go(row+' .tc-target-chart');
    assert.equal(await tab.$eval('#tc-goal-price',n=>n.value),'375');
    await visit('/list/'+id+'?buy=true&find=Iron&sort=price-desc');
    await go('.tc-shop-filter a');
    assert.equal(await tab.$eval('#tc-shop-find select[name=sort]',n=>n.value),'price-desc');
    assert.ok(await tab.$(rowButton));
    await visit('/list/'+id);
    const totals = await tab.$eval('#tc-shopping .tc-cart',node=>node.textContent);
    await go('#tc-shopping a[href*="remaining=1"]');
    assert.equal(await tab.$(rowButton),null);
    assert.equal(await tab.$eval('#tc-shopping .tc-cart',node=>node.textContent),totals);
    await visit('/list/'+id+'?hide-acquired=true&sort=price-desc');
    assert.equal(await tab.$(rowButton),null);
    await go('#tc-row-filter a:first-child');
    assert.equal(new URL(tab.url()).searchParams.has('hide-acquired'),false);
    assert.equal(await tab.$eval('#tc-shop-find select[name=sort]',n=>n.value),'price-desc');
    assert.ok(await tab.$(rowButton));
    await visit('/list/'+id);
    await open();
    // Simulate a collaborator updating just the target since the last render.
    const other = await tab.evaluate(async old=>(await fetch('/api/v1/list/item/edit',{
        method:'POST',headers:{'Content-Type':'application/json'},body:JSON.stringify({...old,target_price:999})
    })).status,changed);
    assert.equal(other,200);
    await setValues(17,10,'','hq');
    await tab.click(save);
    await tab.waitForSelector('#tc-adjust-status a');
    assert.equal((await item()).target_price,999);
    assert.equal((await item()).quantity,15);
    await tab.keyboard.press('Escape');
    await open();
    await tab.click('#tc-remove-row');
    await tab.click('#tc-confirm-remove button:last-child');
    await tab.waitForSelector('#tc-adjust-status a');
    assert.equal((await item()).target_price,999);
    await visit('/list/'+id);
    await open();
    await tab.click('#tc-remove-row');
    await tab.click('#tc-confirm-remove button:first-of-type');
    assert.ok(await tab.$eval('#tc-adjust-form',f=>!f.hidden));
    await tab.click('#tc-remove-row');
    await go('#tc-confirm-remove button:last-child');
    assert.equal(await item(),undefined);
    await tab.setViewport(original);
};
