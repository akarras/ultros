const assert = require('node:assert/strict');
const followPage = require('./topcoat-follow.cjs');

// Static rewards are testable even with no sale history. With data available,
// use the actual price and complete trade count to check the displayed return.
module.exports = async function exchange(tab, visit, world) {
    const root = '#tc-exchange-results';
    const base = '/currency-exchange/25?world='+world+'&currency_amount=20000&show=all';
    const rows = () => tab.$$eval('#tc-exchange-results tbody tr',trs=>trs.map(row=>{
        const values = [...row.cells].slice(1).map(cell=>[cell.dataset.field,cell.innerText.trim().replaceAll(',','')]);
        return {item:row.cells[0].dataset.listItem, ...Object.fromEntries(values)};
    }));
    const follow = selector=>followPage(tab,selector,tab.isJavaScriptEnabled());
    await visit('/currency-exchange?currency=wolf+mark');
    assert.ok(await tab.$('#tc-currencies a[href="/currency-exchange/25"]'));
    await visit(base+'&sort=qty&dir=desc&hide-cols=shops');
    const offers=await rows();
    assert.ok(offers.length);
    assert.deepEqual(Object.keys(offers[0]),['item','cost','number_received','price_per_item','total_profit','hours_between_sales']);
    let largest=Infinity;
    for(const offer of offers) {
        const [cost, amount] = offer.cost.split(' → ').map(Number);
        const qty = Math.floor(20000/cost)*amount;
        assert.equal(Number(offer.number_received),qty);
        assert.ok(qty<=largest);
        largest=qty;
        if(offer.price_per_item!=='—') assert.equal(Number(offer.total_profit),Number(offer.price_per_item)*qty);
    }
    const source=offers[0].item;
    const reward = new URL(await tab.$eval(root+' tbody .tc-list-choice a', a=>a.href));
    assert.equal(reward.pathname, '/item/'+world+'/'+source);
    assert.equal(reward.searchParams.get('quality'), 'nq');
    const mounted=await tab.evaluateHandle(()=>[...document.querySelectorAll('#tc-site-nav,#tc-exchange > .app-inline-ad')]);
    await follow(root+' thead th[aria-sort="descending"] a');
    assert.equal(new URL(tab.url()).searchParams.get('dir'),'asc');
    assert.ok(await tab.$(root+' thead th[aria-sort=ascending] a[data-topcoat-link]'));
    const sorted=await rows();
    assert.ok(sorted.every((offer,i)=>!i||Number(offer.number_received)>=Number(sorted[i-1].number_received)));
    assert.ok(await mounted.evaluate(nodes=>nodes.length>=2 && nodes.every(n=>n.isConnected)));
    await mounted.dispose();
    // The market form must re-scope saved views on the new document.
    const market='#tc-exchange-calculate [name=world]';
    const other=await tab.$eval(market,n=>[...n.options].find(o=>o.value&&o.value!==n.value).value);
    await tab.select(market,other);
    await follow('#tc-exchange-calculate button');
    assert.equal(new URL(tab.url()).searchParams.get('world'),other);
    const views='#tc-exchange .tc-title button[aria-haspopup=dialog]';
    await tab.waitForSelector(views);
    assert.equal((await tab.$$(views)).length,1);
    await tab.click(views);
    const pinned='#tc-views [name=view-market] option[value=pin]';
    await tab.waitForSelector(pinned);
    assert.equal(await tab.$eval(pinned,n=>n.textContent),'Always '+other);
    await tab.keyboard.press('Escape');
    await tab.waitForSelector('#tc-views',{hidden:true});
    const cost=offers[0].cost.split(' → ')[0];
    await visit('/currency-exchange/25?world='+world+'&currency_amount=0&show=all'+
        '&metrics=leftover,cost,trades,number_received,total_profit&sort=cost&dir=asc&field=cost&op=eq&bound='+cost);
    assert.ok(await tab.$eval('#tc-exchange-calculate [name=currency_amount]',n=>n.value==='0'&&n.checkValidity()));
    const empty=await rows();
    assert.ok(empty.length && empty.every(r=>r.cost.split(' → ')[0]===cost && r.trades==='0' &&
        r.leftover==='0' && r.number_received==='0' && ['0','—'].includes(r.total_profit)));
    const classic=new URL(await tab.$eval('.tc-tools .tc-mode',a=>a.href)).searchParams;
    assert.equal(classic.get('currency_amount'),'0');
    assert.equal(classic.get('sort'),'grid:cost');
    assert.equal(classic.get('col-order'),'item.leftover.cost.trades.number_received.total_profit');
    assert.deepEqual(JSON.parse(classic.get('gf')).cost,{op:'eq',value:cost});
    // Reopen Classic's live URL as Beta does, including an intentionally
    // hidden quantity and profit and a filter on an optional column.
    await visit(base+'&metrics=rate,leftover,trades,cost&col-widths=trades.156&sort=trades&dir=asc'+
        '&field=trades&op=range&bound=1');
    const back=new URL(await tab.$eval('.tc-tools .tc-mode',a=>a.href));
    assert.equal(back.searchParams.get('full'),'1');
    assert.equal(back.searchParams.get('sort'),'grid:trades');
    assert.equal(back.searchParams.get('col-order'),'item.rate.leftover.trades.cost');
    assert.deepEqual(JSON.parse(back.searchParams.get('gf')).trades,{op:'range',value:'1,'});
    back.searchParams.delete('full');
    await visit(back.pathname+back.search);
    const restored=await rows();
    assert.ok(restored.length);
    assert.deepEqual(Object.keys(restored[0]),['item','rate','leftover','trades','cost']);
    assert.ok(restored.every((r,i)=>Number(r.trades)>0 && (!i||Number(r.trades)>=Number(restored[i-1].trades))));
    assert.equal(await tab.$eval(root+' th[data-width-key=trades][aria-sort=ascending]',n=>n.style.minWidth),'156px');
    await visit(base+'&metrics=trades,leftover,market-quality,market-scope,market-listing&sort=hours&number_received_min=1');
    assert.ok(await tab.$(root));
    assert.equal(await tab.$eval('#tc-exchange-calculate [name=gf]',e=>JSON.parse(e.value).number_received.value),'1,');
    const metrics=await rows();
    assert.ok(metrics.length && metrics.every(r=>r['market-quality']==='NQ'&&r['market-scope']===world&&Number(r.trades)>0));
    assert.ok(await tab.$$eval(root+' tbody th[data-list-quantity]', cells=>cells.every(cell=>
        cell.querySelector('.tc-list-choice a').textContent.replaceAll(',','').includes('×'+cell.dataset.listQuantity))));
    const hiddenQuality = new URLSearchParams({
        metrics:'trades,rate', gf:JSON.stringify({'market-quality':{op:'eq',value:'HQ'}})
    });
    await visit(base+'&'+hiddenQuality);
    assert.ok(await tab.$(root+' .tc-note'));
    assert.equal((await rows()).length,0,'hidden quality filters apply to NQ rewards');
    await visit(base+'&metrics=cost,leftover,number_received,price_per_item,total_profit,rate&field=trades&op=range&bound=1');
    await tab.click('#tc-column-filters summary');
    await tab.waitForFunction(()=>document.querySelector('#tc-add-rule button').textContent==='Set history');
    await tab.select('#tc-add-rule [name=field]','item');
    await tab.select('#tc-add-rule [name=op]','present');
    await follow('#tc-add-rule button');
    assert.equal(await tab.$eval('#tc-exchange-calculate [name=gf]',input=>Object.keys(JSON.parse(input.value)).length),2);
    const custom=await rows();
    for(const offer of custom) {
        const [cost, amount] = offer.cost.split(' → ').map(Number);
        assert.equal(Number(offer.leftover),20000%cost);
        if (offer.price_per_item==='—') {
            assert.equal(offer.rate,'—');
        } else {
            assert.equal(Number(offer.rate).toFixed(2),(Number(offer.price_per_item)*amount/cost).toFixed(2));
        }
    }
    // Follow a reward back to the source, including its NPC link when available.
    await visit('/item/'+world+'/'+source+'?view=sources#exchange-sources');
    assert.ok(await tab.$('#exchange-sources'));
    await tab.setJavaScriptEnabled(false);
    try {
        await visit(base+'&cols=cost,hours_between_sales&sort=price');
        const initial=await rows();
        assert.ok(initial.length);
        assert.ok(initial.every(r=>'cost' in r && 'hours_between_sales' in r && !('price_per_item' in r)));
        await tab.$eval('#tc-exchange-calculate [name=currency_amount]',input=>input.value='1');
        await follow('#tc-exchange-calculate button');
        assert.ok((await rows()).every(r=>Number(r.number_received)<=Number(r.cost.split(' → ')[1])));
    } finally {
        await tab.setJavaScriptEnabled(true);
    }
};
