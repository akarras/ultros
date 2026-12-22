const assert = require('node:assert/strict');
const followPage = require('./topcoat-follow.cjs');

// A market field belongs to the complete candidate set, even when hidden.
// The chart columns alone are a visible-page projection.
module.exports = async function marketColumns(tab, visit, world) {
    const path = '/vendor-sell/' + world + '?profit=-50000000&quality=nq';
    const rules = filters => '&gf=' + encodeURIComponent(JSON.stringify(filters));
    const go = (selector, scripted) => followPage(tab, selector, scripted);
    const cells = () => tab.$$eval('#tc-trades tbody tr', rows => rows.map(row => ({
        id: row.querySelector('th').dataset.listItem,
        ...Object.fromEntries([...row.querySelectorAll('[data-field]')].map(cell =>
            [cell.dataset.field, cell.textContent.trim().replaceAll(',','')]))
    })));
    const count = () => tab.$eval('#tc-results h2',h=>Number(h.textContent.split(' ')[0].replaceAll(',','')));
    const check = async scripted => {
        // Widen a custom table, then restore its order and constraints.
        const native = path + '&metrics=tax,quality,listing&rank=listing&dir=asc';
        await visit(native);
        if (!await tab.$('#tc-trades')) {
            assert.notEqual(process.env.TEST_PRICING, '1','a populated market is required');
            return;
        }
        assert.equal(await tab.$('#tc-columns [value="market-trend-7"]'),null);
        const before = await cells();
        await go('#tc-results .tc-market-fields', scripted);
        assert.equal(await tab.$$eval('#tc-columns [value^="market-"]',n=>n.length>50),true);
        const active = await cells();
        assert.deepEqual(active.map(r=>r.id),before.map(r=>r.id));
        assert.ok(active.every(r=>Object.hasOwn(r,'market-sale-median') && Object.hasOwn(r,'market-trend-7')));
        assert.equal(await tab.$('#tc-add-rule [value="market-trend-7"]'),null);
        await go('#tc-results .tc-market-fields', scripted);
        assert.deepEqual(await cells(),before);

        // A threshold above the first 40 prices cannot be satisfied by
        // client-only filtering of the original page.
        const firstPrice = Number(before.at(-1).listing)+1;
        const gf = rules({'market-listing':{op:'range',value:firstPrice+','}});
        const sorted = path + '&rank=market-listing&dir=desc'+gf;
        await visit(sorted+'&metrics=listing,quality,market-listing,market-world,market-quality');
        const full = await cells();
        const total = await count();
        if (process.env.TEST_PRICING==='1') {
            assert.equal(full.length,40);
            assert.ok(total>40);
        }
        assert.ok(full.every((row,i)=>row['market-listing']===row.listing &&
            row['market-quality']==='NQ' && row['market-world']===world &&
            Number(row.listing)>=firstPrice && (!i || Number(row.listing)<=Number(full[i-1].listing))));
        await visit(sorted+'&metrics=tax');
        assert.equal(await count(),total);
        assert.deepEqual((await cells()).map(r=>r.id),full.map(r=>r.id));
        // With scripts the whole market scrolls in one table, without a pager.
        if (total > 40 && !scripted) {
            await go('#tc-results .tc-pager a:last-child', scripted);
            assert.ok((await cells()).every(r=>!full.some(f=>f.id===r.id)));
        }
        if (!scripted || process.env.TEST_PRICING!=='1') return;
        await visit(path + '&metrics=market-listing,market-trend-7,market-sale-median,market-floor-30,market-drift-7&rank=market-sale-median' +
            rules({'market-sale-median':{op:'present',value:''}}));
        const sales = await cells();
        assert.ok(sales.length);
        assert.ok(sales.every((row,i)=>Number(row['market-sale-median'])>0 &&
            (!i || Number(row['market-sale-median'])<=Number(sales[i-1]['market-sale-median']))));
        const csv = await tab.$eval('.tc-export-all',async a=>{
            const response=await fetch(a.href);
            return [response.status,(await response.text()).trimEnd().split('\r\n')];
        });
        assert.equal(csv[0],200);
        assert.equal(csv[1].length,(await count())+1);
        assert.equal(csv[1][0],'Item,Context,Lowest listing,Median sale · window,Details,Market URL');
        sales.forEach((row,i)=>assert.ok(csv[1][i+1].includes(',NQ,'+row['market-listing']+','+row['market-sale-median']+',')));
    };
    await check(true);
    await tab.setJavaScriptEnabled(false);
    try { await check(false); } finally { await tab.setJavaScriptEnabled(true); }
};
