const assert = require('node:assert/strict');

// TEST_AUTH=1 needs no market seed. Optionally pass TEST_SELLER=<test user id>
// with retainers in the test DB to exercise the real subscription and armed
// copy/list actions. Never mutate a player's retainer registrations.
async function checkRetainers(tab, visit, base) {
    const checkReport = async () => {
        const viewer = await tab.$eval('.tc-tools', tools=>tools.dataset.viewer);
        const result = await tab.evaluate(async viewer=>{
            const overview = await fetch('/api/v2/user/retainer/listings');
            const quote = await fetch('/api/v2/user/retainer/undercuts');
            const endpoint = '/market-beta/retainers/undercuts/report';
            const fragment = await fetch(endpoint,{headers:{'X-Ultros-Viewer':viewer}});
            const stale = await fetch(endpoint,{headers:{'X-Ultros-Viewer':viewer + '0'}});
            const {retainers} = await overview.json();
            const {listed,undercuts} = await quote.json();
            const all = retainers.flatMap(([,group])=>group.flatMap(([,rows])=>rows));
            const unique = new Set(all.map(r=>r.world_id+':'+r.item_id));
            return {
                rows:all.length,watched:unique.size,
                complete:listed.length===unique.size && listed.every(([w,i])=>unique.has(w+':'+i)),
                undercuts:undercuts.flatMap(([,group])=>group.flatMap(([,rows])=>rows)),
                cache:[overview,quote,fragment,stale].map(r=>r.headers.get('cache-control')),
                staleStatus:stale.status,staleBody:await stale.text(),html:await fragment.text()
            };
        },viewer);
        assert.equal(result.staleStatus,409);
        assert.equal(result.staleBody,'');
        assert.ok(result.complete,'Must watch current price leaders as well');
        for (const header of result.cache) assert.match(header,/private.*no-store/);
        assert.match(result.html,/^<section id="tc-retainer-report"/);
        assert.doesNotMatch(result.html,/<script|__ULTROS_BOOTSTRAP__|<html|adsbygoogle/);
        assert.equal((await tab.$$('#tc-retainer-report tr[data-item]')).length,Math.min(40,result.rows));
        if (!result.rows) return;
        assert.ok(await tab.$('#tc-retainer-report .tc-stats'));
        if (await tab.$('#tc-retainer-report[data-subscription]:not([data-subscription=""])')) {
            await tab.waitForSelector('#tc-live-status.tc-online');
            const pause = '#tc-live-toggle';
            await tab.click(pause);
            assert.equal(await tab.$eval('#tc-live-status',node=>node.textContent),'Paused');
            const refresh = tab.waitForResponse(r=>r.url().includes('/market-beta/retainers/listings/report'));
            await tab.click(pause);
            assert.equal((await refresh).status(),200);
            await tab.waitForFunction(()=>document.querySelector('#tc-live-status').textContent.startsWith('Live · '));
            await tab.waitForSelector('#tc-retainer-report .tc-list-pick');
            await tab.click('#tc-retainer-report .tc-list-pick');
            await tab.waitForSelector('#tc-add[open]');
            await tab.keyboard.press('Escape');
        }
        await visit('/retainers/undercuts?sort=gap','undercuts');
        const shown=await tab.$$eval('#tc-retainer-report tr[data-item]',rows=>rows.map(row=>({
            seller:+row.dataset.retainer,item:+row.dataset.item,hq:row.dataset.hq==='true',
            target:row.querySelector('[data-column=Target] button')?.dataset.copy || null,
            price:+row.querySelector('[data-column="Your price"] span').textContent.replaceAll(',',''),
            lowest:+row.querySelector('[data-column="World low"] span').textContent.replaceAll(',',''),
        })));
        assert.equal(shown.length,Math.min(40,result.undercuts.length));
        let previous=Infinity;
        for (const row of shown) {
            const gap=row.price-row.lowest;
            assert.ok(gap>0 && gap<=previous);
            previous=gap;
            assert.ok(result.undercuts.some(({current,cheapest})=>current.item_id===row.item
                && current.retainer_id===row.seller && current.hq===row.hq
                && current.price_per_unit===row.price && cheapest===row.lowest));
            assert.equal(row.target,row.lowest>1 ? String(row.lowest-1) : null);
        }
        await visit('/retainers/listings?q=Impossible%20%3Cimg%20src%3Dmissing%3E');
        assert.equal(await tab.$('#tc-retainer-report img'),null);
        assert.match(await tab.$eval('#tc-retainer-report',n=>n.textContent),/No listings match/);
    };
    const seller = process.env.TEST_SELLER;
    if (seller) {
        assert.match(seller,/^\d{1,19}$/);
        await tab.goto(new URL('/test/login?user_id='+seller+'&username=TopcoatSeller&redirect=/retainers/listings',base).href);
        await tab.waitForSelector('.tc-tools[data-viewer="'+seller+'"]');
    }
    await visit('/retainers/listings','retainers');
    await checkReport();
    if(seller) await require('./topcoat-retainer-detail.cjs')(tab.browser(),base,seller);
    await require('./topcoat-wallet.cjs').checkGil(tab,visit);
    await require('./topcoat-profile.cjs')(tab,visit);
    await require('./topcoat-retainer-editor.cjs')(tab,visit);
    if (seller) {
        await tab.goto(new URL('/test/login?user_id=812741005137620000&username=TopcoatSmoke&redirect=/list',base).href);
        await tab.waitForSelector('.tc-tools[data-viewer="812741005137620000"]');
    }
}
module.exports={checkRetainers};
