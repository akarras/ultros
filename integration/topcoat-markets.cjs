const assert = require('node:assert/strict');

async function verifyFlip(tab,visit,world) {
    const other = world==='Cactuar' ? 'Gilgamesh' : 'Cactuar';
    const go = selector => Promise.all([tab.waitForNavigation({waitUntil:'domcontentloaded'}),tab.click(selector)]);
    await visit('/item/'+world+'/5057?compare-buy-from='+other+'#tc-trade');
    const title = () => tab.$eval('#tc-trade-title',n=>n.textContent);
    assert.ok((await title()).includes(other+' → '+world));
    const amounts = await tab.$$eval('#tc-trade dd',nodes=>nodes.map(n=>Number(n.textContent.replaceAll(',','').replace('−','-'))));
    if (amounts.length===5) {
        const [buy,cost,,profit,total] = amounts;
        assert.equal(total,profit*(cost/buy));
        assert.equal(await tab.$$eval('#tc-trade .tc-loss',nodes=>nodes.length),profit<=0 ? 2 : 0);
    } else {
        assert.ok(amounts.length===0 || amounts.length===2);
        assert.ok(!await tab.$('#tc-trade :is(.tc-gain,.tc-loss)'));
    }
    await go('#tc-trade a[href*="against="]');
    assert.equal(await tab.$eval('#tc-against',n=>n.value),other);
    await go('#tc-trade a[href*="#tc-trade"]');
    assert.ok((await title()).includes(world+' → '+other));
    await go('#tc-trade [aria-label="Dismiss flip check"]');
    assert.equal(await tab.$('#tc-trade'),null);
    await visit('/item/'+world+'/5057?compare-buy-from='+world);
    assert.equal(await tab.$('#tc-trade'),null);
}

async function filterBasket(tab,visit) {
    const go = selector => Promise.all([tab.waitForNavigation({waitUntil:'domcontentloaded'}),tab.click(selector)]);
    const hidden = () => tab.$$eval('.tc-omit input:checked',nodes=>nodes.map(n=>n.value).sort());
    const chart = () => tab.$$eval('.tc-chart-table li',rows=>rows.map(n=>n.textContent));
    await visit('/item/North-America/5057?view=basket&quality=nq&need=35');
    const original = await chart();
    await tab.click('.tc-omit summary');
    for (const value of [63,79]) await tab.click('.tc-omit input[value="'+value+'"]');
    await go('.tc-omit button');
    assert.deepEqual(await hidden(),['63','79']);
    assert.equal(await tab.$eval('.tc-basket-form [name=need]',n=>n.value),'35');
    if (process.env.TEST_PRICING === '1') assert.deepEqual(await chart(),original);
    await go('.tc-basket-form button');
    assert.deepEqual(await hidden(),['63','79']);
    assert.ok(await tab.$$eval('.tc-basket-stacks td[data-column="World"]',cells=>
        cells.every(n=>!['Gilgamesh','Cactuar'].includes(n.textContent))));
    await go('#listings a[href*="view=worlds"]');
    assert.ok(await tab.$$eval('#listings tbody th a',nodes=>nodes.every(n=>!['Gilgamesh','Cactuar'].includes(n.textContent))));
    await go('.tc-omit a');
    assert.deepEqual(await hidden(),[]);
    assert.equal(new URL(tab.url()).searchParams.get('exclude-worlds'),null);
    await visit('/item/North-America/5057?exclude-worlds=63%2C79');
    assert.deepEqual(await hidden(),['63','79']);
}
module.exports = {verifyFlip,filterBasket};
