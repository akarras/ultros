'use strict';
const assert = require('node:assert/strict');
const followPage = require('./topcoat-follow.cjs');

function selectedMarketFits(el) {
    const text = el.selectedOptions[0].textContent;
    const style = getComputedStyle(el);
    const ctx = document.createElement('canvas').getContext('2d');
    ctx.font = [style.fontWeight,style.fontSize,style.fontFamily].join(' ');
    const width = ctx.measureText(text).width + parseFloat(style.paddingLeft);
    return width + 18 <= el.clientWidth; // native dropdown arrow
}

// Forced colors remove backgrounds and shadows. Check the selection in
// that mode, then enlarge only the text at two layout boundaries.
async function checkReadingModes(tab, visit, item, pricing) {
    const session = await tab.createCDPSession();
    try {
        for (const width of [320,1024]) {
            await tab.setViewport({width,height:844,isMobile:width===320,hasTouch:width===320});
            await visit(item+'?quality=hq');
            if (width===320) {
                await session.send('Emulation.setEmulatedMedia',{
                    features:[{name:'forced-colors',value:'active'}]
                });
                for (const group of ['.tc-quality','#history']) {
                    assert.ok(await tab.$eval(group,nav=>{
                        const line = link => getComputedStyle(link).textDecorationLine;
                        return matchMedia('(forced-colors: active)').matches &&
                            line(nav.querySelector('a[aria-current=true]')).includes('underline') &&
                            !line(nav.querySelector('a[aria-current=false]')).includes('underline');
                    }),group+' needs a visible selection in forced colors');
                }
                await session.send('Emulation.setEmulatedMedia',{features:[]});
            }
            await tab.evaluate(()=>{
                document.documentElement.style.fontSize='200%';
                document.querySelector('#history details').open=true;
            });
            const clipped = await tab.evaluate(()=>{
                const selectors = ['html','.tc-tools','.tc-search','.tc-identity',
                    '.tc-market-bar .tc-controls','.tc-quality','.tc-stats','#history'];
                const failed = selectors.filter(selector=>{
                    const el = document.querySelector(selector);
                    return !el || el.scrollWidth > el.clientWidth+1;
                });
                for (const el of document.querySelectorAll('#history details a, #listings > .tc-scroll')) {
                    if (el.scrollWidth > el.clientWidth+1) failed.push(el.textContent.slice(0,30));
                }
                return failed;
            });
            assert.deepEqual(clipped,[],'Clipped at '+width+'px with 200% text: '+clipped);
            assert.ok(await tab.$eval('#overview h1',h=>{
                const range = document.createRange();
                range.selectNodeContents(h);
                return range.getClientRects().length <= 2;
            }), 'Iron Ingot should fit in at most two lines');
            assert.ok(await tab.$eval('.tc-market-bar select',selectedMarketFits),'Clipped market');
            if (width===320 && pricing) {
                await tab.focus('.tc-check-price');
                await tab.keyboard.press('Enter');
                assert.ok(await tab.$eval('#tc-real-prices',el=>el.matches(':popover-open') &&
                    el.scrollWidth<=el.clientWidth+1 && el.querySelector('button').getBoundingClientRect().right<=320));
                await tab.keyboard.press('Escape');
            }
            await tab.focus('#tc-find');
            assert.ok(await tab.$eval('#tc-find',el=>el.clientWidth>3*parseFloat(getComputedStyle(el).fontSize)),'No room to type a search');
            if (width===1024) {
                assert.ok(await tab.$$eval('#tc-site-nav .side-nav-label',labels=>
                    labels.some(el=>el.offsetWidth>0) && labels.every(el=>el.scrollWidth<=el.clientWidth+1)));
            }
            await tab.evaluate(()=>document.documentElement.style.removeProperty('font-size'));
        }
    } finally {
        await session.detach();
    }
}

// Follow the rendered destinations, including with JavaScript disabled.
// Section counts and destinations share the active market. The explicit
// Back link restores the market that launched a regional comparison.
module.exports = async function itemDecisions(tab, visit, scripting) {
    const pricing = process.env.TEST_PRICING === '1';
    const item = '/item/Gilgamesh/5057';
    const link = async selector => new URL(await tab.$eval(selector,a=>a.href));
    const follow = selector=>followPage(tab,selector,scripting);
    const scope = () => tab.$eval('#overview',section=>section.dataset.scope);
    const checkState = () => {
        const query = new URL(tab.url()).searchParams;
        assert.equal(query.get('quality'),'hq');
        assert.equal(query.get('exclude-worlds'),'73');
        assert.equal(query.get('order'),'total');
        assert.equal(query.get('page'),null);
    };
    await visit(item+'?market=Aether&quality=hq&order=total&exclude-worlds=73&page=2');
    for (const selector of ['.tc-identity','#tc-item-details']) {
        const label = await tab.$eval(selector,n=>n.textContent);
        assert.match(label,/Iron Ingot/);
        assert.doesNotMatch(label,/#?5057/);
    }
    assert.equal(await scope(),'Aether');
    const classic = await link('.tc-tools .tc-mode');
    assert.equal(classic.pathname,'/item/Aether/5057');
    assert.equal(classic.searchParams.get('full'),'1');
    assert.equal(classic.searchParams.get('market'),null);
    assert.equal(classic.searchParams.get('exclude-worlds'),'73');
    assert.equal(await tab.$eval('.tc-floor[data-match=true]',el=>el.dataset.quality),'HQ');
    assert.equal(await tab.$('.tc-floor[data-quality=NQ] [data-ultros-result=price]'),null);
    assert.equal(await tab.$eval('.tc-vendor-offer',el=>el.dataset.saves),'false');
    await follow('#history .tc-compare-worlds');
    assert.equal(await scope(),'North-America');
    checkState();
    if (pricing) {
        assert.ok(await tab.$('#listings [data-column="HQ from"]'));
        assert.equal(await tab.$('#listings [data-column="NQ from"]'),null);
    }
    await tab.type('.tc-stack-search input[type=number]', '5');
    await follow('.tc-stack-search button');
    assert.equal(await scope(),'North-America');
    checkState();
    for (const view of ['listings','sales','basket','sources','verdicts']) {
        const href = await link('#history a[href*="view='+view+'"]');
        assert.equal(href.searchParams.get('market'),'North-America',view);
    }
    await follow('.tc-return-market');
    assert.equal(await scope(),'Aether');
    checkState();
    if (pricing) {
        const totals = await tab.$$eval('#listings tbody tr td:nth-child(5)',cells=>
            cells.map(n=>Number(n.textContent.replace(/\D/g,''))));
        assert.deepEqual(totals,totals.toSorted((a,b)=>a-b));
        assert.equal(await tab.$eval('#listings tbody tr td:nth-child(2)',n=>n.textContent),'HQ');
        const world = await tab.$eval('#listings tbody th a',n=>n.textContent);
        await follow('#listings tbody th a');
        assert.equal(await scope(),world);
        checkState();
        await follow('#listings thead a[href*="order=recent"]');
        assert.equal(await tab.$$eval('#listings thead [aria-current=true]',links=>links.length),1);
        assert.equal(await tab.$eval('#listings th[aria-sort=descending] a',a=>a.getAttribute('aria-current')),'true');
    }

    await visit(item+'?compare-buy-from=Cactuar&quality=nq');
    await follow('#history .tc-compare-worlds');
    assert.equal(await tab.$('#tc-trade'),null);
    await follow('.tc-return-market');
    assert.equal(new URL(tab.url()).searchParams.get('compare-buy-from'),'Cactuar');
    assert.equal(await scope(),'Gilgamesh');

    await visit(item+'?quality=nq');
    if (pricing) {
        const amount = selector => tab.$eval(selector,n=>Number(n.textContent.replace(/\D/g,'')));
        const here = await amount('.tc-floor[data-quality=NQ] dd');
        const nearby = await tab.$$eval('.tc-nearby-price dd.tc-gil',cells=>cells.map(n=>Number(n.textContent.replace(/\D/g,''))));
        assert.ok(nearby.length>=1 && nearby.length<=2);
        // Each wider area is there only because it is at least as cheap.
        assert.deepEqual([here,...nearby],[here,...nearby].toSorted((a,b)=>b-a));
        assert.ok(await amount('.tc-craft-price dd')>0);
        assert.match(await tab.$eval('.tc-recent-sales dd',n=>n.textContent),/^\d+(\.\d)?$/);
    }
    const vendor = await link('.tc-vendor-offer a');
    assert.equal(vendor.hash,'#tc-vendors');
    assert.equal(vendor.searchParams.get('view'),'sources');
    if (pricing) assert.equal(await tab.$eval('.tc-vendor-offer',n=>n.dataset.saves),'true');
    await follow('.tc-vendor-offer a');
    assert.ok(await tab.$('#tc-vendors a[href^="/npc/"]'));
    await visit(item+'?view=verdicts&exclude-worlds=63');
    const restore = '#tc-sell a';
    assert.ok(await tab.$(restore));
    assert.equal((await link(restore)).searchParams.has('exclude-worlds'),false);
    assert.equal(await tab.$('#tc-sell dd'),null);

    for (const quality of ['hq','nq']) {
        await visit(item+'?view=verdicts&quality='+quality);
        const recipe = await link('#tc-craft-quote a');
        for (const key of ['require-hq','output-hq']) {
            assert.equal(recipe.searchParams.get(key),String(quality==='hq'));
        }
        assert.equal(recipe.searchParams.get('stock'),null);
    }

    // Electrum Ore no longer has a craftable HQ variant. Legacy offers
    // can still appear, and a bookmarked HQ view must never hide its filter.
    const ore = '/item/Gilgamesh/5115';
    await visit(ore);
    const observed = await tab.$eval('#listings',section=>[...section.querySelectorAll('tbody tr')]
        .find(row=>row.cells[1].textContent==='HQ')?.querySelector('.tc-price')?.textContent);
    if (observed) {
        assert.equal(await tab.$eval('.tc-floor[data-quality=HQ] .tc-gil',n=>n.textContent),observed);
        assert.ok(await tab.$eval('.tc-quality [data-filter-quality=hq]',a=>a.checkVisibility()));
    }
    await visit(ore+'?quality=hq');
    assert.ok(await tab.$eval('.tc-quality [aria-current=true]',a=>a.checkVisibility() && a.textContent==='HQ'));
    assert.ok(await tab.$('.tc-floor[data-quality=HQ][data-match=true]'));

    const originalViewport = tab.viewport();
    for (const width of [1440,390,320]) {
        await tab.setViewport({width,height:844,isMobile:width<600,hasTouch:width<600});
        await visit(item);
        if (pricing) {
            const dialog = '#tc-real-prices';
            await tab.focus('.tc-check-price');
            await tab.keyboard.press('Enter');
            assert.ok(await tab.$eval(dialog,el=>el.matches(':popover-open') &&
                el.scrollWidth<=el.clientWidth+1 && el.contains(document.activeElement)));
            const rows = await tab.$$eval(dialog+' tbody tr',elems=>elems.map(el=>[
                el.cells[0].textContent, el.cells[1].textContent, el.cells[3].textContent
            ]));
            assert.deepEqual(rows.map(r=>r[0]),['NQ','HQ']);
            for (const [quality,price,count] of rows) {
                assert.equal(price,await tab.$eval('.tc-floor[data-quality='+quality+'] dd',e=>e.textContent));
                assert.match(count,/^\d+ of \d+$/);
            }
            assert.equal((await link(dialog+' a')).searchParams.get('view'),'sales');
            await tab.keyboard.press('Escape');
            assert.ok(await tab.$eval('.tc-check-price',el=>el===document.activeElement));
        }
        const nav = '#history';
        assert.ok(await tab.$eval(nav,el=>el.scrollWidth<=el.clientWidth+1));
        assert.ok(await tab.$eval(nav,el=>[...el.querySelectorAll(':scope > a')].every(
            a=>a.getBoundingClientRect().right<=innerWidth && a.getBoundingClientRect().width>0)));
        if (width < 600) {
            const control = nav+' summary';
            assert.ok(await tab.$eval(control,el=>el.checkVisibility()));
            await tab.focus(control);
            await tab.keyboard.press('Enter');
            assert.ok(await tab.$eval(nav+' details',el=>el.open));
        } else {
            await tab.focus(nav+' .tc-compare-worlds');
        }
        await tab.keyboard.press('Tab');
        assert.equal(await tab.evaluate(()=>document.activeElement?.href
            && new URL(document.activeElement.href).searchParams.get('view')),'depth',
            'All secondary sections must be keyboard reachable');
        assert.ok(await tab.$eval(nav+' a[href*="view=verdicts"]',el=>el.checkVisibility()));
        await follow(nav+' a[href*="view=verdicts"]');
        assert.ok(await tab.$('#tc-craft'));
        assert.equal(await tab.$$eval('[data-item-section-nav]',nodes=>nodes.length),1);

        if (pricing) {
            await visit(item+'?period=7');
            // Simulate a late chunk deterministically, even with a hot cache.
            // Removing the streamed result reveals the actual loading state.
            const shift = await tab.evaluate(async () => {
                await document.fonts.ready;
                const top = () => document.querySelector('#listings').getBoundingClientRect().top;
                const full = top();
                const plotted = !!document.querySelector('#tc-market-series .tc-plot');
                document.querySelector('#tc-page > [data-history="chart"]').remove();
                const loading = document.querySelector('#tc-page > .tc-chart-loading');
                return {height:loading.offsetHeight, moved:Math.abs(full-top()), plotted};
            });
            assert.ok(shift.height > 0);
            if (shift.plotted) assert.ok(shift.moved < 64,
                'History moved listings by '+shift.moved+'px at '+width+'px');
        }
    }
    await visit('/item/Gilgamesh/19765');
    assert.ok(await tab.$eval('#overview .tc-identity',block=>{
        const heading = block.querySelector('h1');
        return heading.offsetWidth >= block.clientWidth-1 &&
            heading.getBoundingClientRect().top >= block.querySelector('.tc-detail-toggle').getBoundingClientRect().bottom;
    }), 'Long equipment names should use the full phone header below Copy and Details');

    // There can be three shortcuts beside a long selected world name.
    // Check the selected text itself, which native selects can silently clip.
    for (const world of ['Cactuar','Halicarnassus','Pandaemonium']) {
        await visit('/item/'+world+'/5057');
        assert.ok(await tab.$eval('.tc-quality',el=>el.scrollWidth<=el.clientWidth+1));
        assert.ok(await tab.$eval('.tc-market-bar select',selectedMarketFits),
            world+' should fit the picker at 320px');
    }
    if (scripting) await checkReadingModes(tab, visit, item, pricing);
    // Classic renders cards on phones. Its desktop virtual grid must be
    // visible when the following comparison scrolls through every rank.
    await tab.setViewport(originalViewport);
    if (scripting) {
        await visit(item+'?view=overlay&range=7d');
        assert.equal(await tab.$$eval('[data-item-section-nav]',nodes=>nodes.length),1);
        assert.ok(await tab.$('#history a[aria-current=true][href="#market-history"]'));
    }
};
