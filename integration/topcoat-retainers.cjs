const shard=require('./topcoat-shard.cjs');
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
            // Retainers nobody has claimed for a character come last.
            const shops = [...retainers].sort(([a],[b])=>!a-!b).flatMap(([,group])=>group.map(([r,rows])=>({
                id:r.id,name:r.name,count:rows.length,
            })));
            const unique = new Set(all.map(r=>r.world_id+':'+r.item_id));
            return {
                rows:all.length,watched:unique.size,shops,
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
        if (!result.shops.length) {
            assert.ok(await tab.$('#tc-retainer-report a[href="/retainers/edit#tc-track"]'));
            assert.equal(await tab.$('#tc-retainers .tc-controls, #tc-live-toggle'),null);
        }
        if (!result.rows) return;
        assert.ok(await tab.$('#tc-retainer-report .tc-stats'));
        // One retainer needs no picker.
        const shelf=result.shops.length>1 ? result.shops : [];
        assert.deepEqual(await tab.$$eval('#tc-shop-picker a[data-shop]',links=>links.map(a=>[
            +a.dataset.shop, a.lastElementChild.textContent,
        ])),shelf.map(shop=>{
            const behind=result.undercuts.filter(r=>r.current.retainer_id===shop.id).length;
            return [shop.id,behind ? behind+' of '+shop.count+' undercut' : shop.count+' listed'];
        }));
        // The comparison table should fit a tablet with the sidebar open,
        // including the source and timestamp for private listings.
        const initial=tab.viewport();
        if(initial) {
            try {
                await tab.setViewport({...initial,width:1024});
                assert.ok(await tab.$eval('#tc-retainer-report .tc-scroll',
                    el=>el.scrollWidth<=el.clientWidth+1 && document.documentElement.scrollWidth<=innerWidth+1));
            } finally { await tab.setViewport(initial); }
        }
        if (await tab.$('#tc-retainer-report[data-subscription]:not([data-subscription=""])')) {
            await tab.waitForSelector('#tc-live-status.tc-online');
            const pause = '#tc-live-toggle';
            await tab.click(pause);
            assert.equal(await tab.$eval('#tc-live-status',node=>node.textContent),'Paused');
            await tab.click('#tc-shop-pricing summary');
            const refresh = tab.waitForResponse(r=>shard.args(r.request(),'retainers/report')?.[0].startsWith('/market-beta/retainers/listings/report'));
            await tab.click(pause);
            await tab.focus('#tc-shop-pricing summary');
            assert.equal((await refresh).status(),200);
            await tab.waitForFunction(()=>document.querySelector('#tc-live-status').textContent.startsWith('Live · '));
            assert.ok(await tab.$('#tc-shop-pricing[open]'));
            assert.ok(await tab.$('#tc-shop-pricing summary:focus'));
            await tab.keyboard.press('Enter');
            assert.equal(await tab.$('#tc-shop-pricing[open]'),null);
            await tab.waitForSelector('#tc-retainer-report .tc-list-pick');
            await tab.$eval('#tc-retainer-report .tc-list-pick',el=>el.scrollIntoView({block:'center'}));
            await tab.click('#tc-retainer-report .tc-list-pick');
            await tab.waitForSelector('#tc-add[open]');
            await tab.keyboard.press('Escape');
        }
        await visit('/retainers/undercuts?sort=gap','undercuts');
        const shown=await tab.$$eval('#tc-retainer-report tr[data-item]',rows=>rows.map(row=>({
            seller:+row.dataset.retainer,item:+row.dataset.item,hq:row.dataset.hq==='true',
            market:row.querySelector('th a').href,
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
            const market=new URL(row.market);
            assert.equal(market.hash,'#listings');
            assert.equal(market.searchParams.get('quality'),row.hq?'hq':null);
        }
        // The selected retainer must be exact, even for similar names. A
        // retainer change resets pagination without losing search or order.
        const shop=result.shops.reduce((a,b)=>a.count>=b.count?a:b);
        if(shelf.length) try {
            await tab.setJavaScriptEnabled(false);
            await visit('/retainers/listings?page=19&sort=value&q='+encodeURIComponent(shop.name));
            const sellerLink='#tc-shop-picker [data-shop="'+shop.id+'"]';
            await tab.waitForSelector(sellerLink,{visible:true});
            await Promise.all([tab.waitForNavigation({waitUntil:'domcontentloaded'}),tab.click(sellerLink)]);
            const scope=new URL(tab.url()).searchParams;
            assert.equal(scope.get('retainer'),String(shop.id));
            assert.equal(scope.get('sort'),'value');
            assert.equal(scope.get('q'),shop.name);
            assert.equal(scope.has('page'),false);
        } finally { await tab.setJavaScriptEnabled(true); }
        else await visit('/retainers/listings?retainer='+shop.id);
        const inspectScope=async(count)=>{
            const sellers=await tab.$$eval('#tc-retainer-report tr[data-item]',rows=>rows.map(r=>+r.dataset.retainer));
            assert.equal(sellers.length,Math.min(40,count));
            assert.ok(sellers.every(id=>id===shop.id));
            assert.equal(await tab.$eval('#tc-retainers [name=retainer]',el=>el.value),String(shop.id));
            if(shelf.length)assert.equal(await tab.$eval('#tc-shop-picker [aria-current=true]',a=>+a.dataset.shop),shop.id);
        };
        await inspectScope(shop.count);
        const undercut=await tab.$eval('#tc-retainers .tc-tabs a[href^="/retainers/undercuts"]',a=>a.getAttribute('href'));
        await visit(undercut);
        await inspectScope(result.undercuts.filter(r=>r.current.retainer_id===shop.id).length);
        const unknown=result.shops.reduce((n,s)=>Math.max(n,s.id),0)+1;
        if(unknown<=2147483647) {
            await visit('/retainers/listings?retainer='+unknown);
            assert.equal(await tab.$('#tc-retainer-report tr[data-item]'),null);
            assert.match(await tab.$eval('#tc-retainer-report',n=>n.textContent),/isn’t in your tracked listings/);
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
