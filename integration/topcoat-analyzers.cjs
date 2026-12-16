// Real server, real browser. Gathered scrip rows come from the game pack,
// so the column, ranking and paging checks run even on a new market.
const assert = require('node:assert/strict');

// Exercise the inspector against the deterministic game-pack table. It
// shouldn't alter the export, fetch fresh prices, or require a mouse.
async function compareRows(tab) {
    const selector = '#tc-trades tbody tr';
    const panel = '#tc-inspect';
    const csv = () => tab.evaluate(async () => {
        const {pageCsv} = await import('/static/workspace-analysis.js');
        return pageCsv(document.querySelector('#tc-trades'));
    });
    const snapshot = await csv();
    const network = [];
    const track = r => {
        if (['xhr', 'fetch', 'document'].includes(r.resourceType()) &&
            /\/scrip-sources\/|\/api\/v\d+\/.*(?:listing|sale|pricing)/.test(r.url())) network.push(r.url());
    };
    tab.on('request', track);
    try {
        const trigger=selector+':first-child .tc-inspect-open';
        await tab.focus(trigger);
        await tab.keyboard.press('Enter');
        assert.equal(await tab.$eval(trigger,b=>b.getAttribute('aria-expanded')),'true');
        assert.ok(await tab.$eval(panel,e=>e.contains(document.activeElement)));
        await tab.keyboard.press('Escape');
        assert.ok(await tab.$eval(trigger,b=>document.activeElement===b && b.getAttribute('aria-expanded')==='false'));
        await tab.focus(selector);
        await tab.keyboard.press('p');
        assert.ok(await tab.$(selector+'.tc-pinned'));
        assert.match(await tab.$eval(panel+' .tc-inspect-body', e => e.innerText), /Pinned/);
        await tab.keyboard.press('ArrowDown');
        await tab.waitForSelector(panel+' .tc-compare-rows');
        const summary = await tab.evaluate(() => {
            const rows = document.querySelectorAll('#tc-trades tbody tr');
            const number = cell => Number(cell.textContent.replaceAll(',','').replace('−','-'));
            const expected = number(rows[1].querySelector('[data-field=amount]')) -
                number(rows[0].querySelector('[data-field=amount]'));
            const cells = [...document.querySelectorAll('.tc-compare-rows tbody tr')];
            const amount = cells.find(row => row.cells[0].textContent === 'Scrips');
            return {expected, change: number(amount.cells[3]), focused: document.activeElement === rows[1],
                selected: rows[1].getAttribute('aria-current'), count: cells.length};
        });
        assert.equal(summary.expected,summary.change);
        assert.ok(summary.focused);
        assert.equal(summary.selected,'true');
        assert.equal(summary.count,3);
        await tab.click(panel+' [aria-label="Previous result"]');
        assert.ok(await tab.$(selector+'.tc-pinned.tc-selected'));
        assert.equal(await tab.$('.tc-compare-rows'),null);
        await tab.click(panel+' [aria-label="Next result"]');
        assert.ok(await tab.$('.tc-compare-rows'));
        await tab.click(panel+' [aria-pressed=true]');
        assert.equal(await tab.$('.tc-pinned'),null);
        assert.equal(await tab.$('.tc-compare-rows'),null);
        await tab.keyboard.press('Escape');
        assert.ok(await tab.$eval(panel, e => e.hidden));
        assert.equal(await tab.$(selector+'.tc-selected'),null);
        assert.ok(await tab.$eval(selector+':nth-child(2)',e=>document.activeElement === e));
        assert.equal(await csv(),snapshot);
        assert.deepEqual(network,[]);
    } finally {
        tab.off('request',track);
    }
}

async function exerciseLayout(tab, visit, world) {
    const ready = () => tab.waitForSelector('#tc-page[data-navigate=analysis]');
    const go = async (selector, inPlace=true) => {
        const [response]=await Promise.all([
            tab.waitForNavigation({waitUntil:'domcontentloaded'}),
            tab.click(selector),
        ]);
        if (inPlace) assert.equal(response,null,'Expected an in-place analyzer refresh for '+selector);
        else assert.equal(response.headers()['x-ultros-renderer'],'server');
        await ready();
    };
    const headings = () => tab.$$eval('#tc-trades thead th',cells=>cells.map(c=>c.textContent.trim()));
    const sorted = async direction => {
        const values = await tab.$$eval('#tc-trades [data-column=Scrips]',cells=>cells.map(c=>Number(c.textContent.replaceAll(',',''))));
        assert.ok(values.length > 1);
        assert.deepEqual(values,[...values].sort((a,b)=>direction*(a-b)));
        return values;
    };
    await visit('/scrip-sources/'+world+'?scrip=PurpleGatherers&rank=amount&page=2');
    await ready();
    await tab.waitForSelector('.tc-export');
    await tab.click('.tc-pick');
    const box = key=>'#tc-columns input[value="'+key+'"][name=metrics]';
    for (const key of ['cost','efficiency','currency']) await tab.click(box(key));
    const up = '[aria-label="Move Currency up"]';
    await tab.waitForSelector(up,{visible:true});
    await tab.focus(up);
    await tab.keyboard.press('Enter');
    assert.ok(await tab.$eval(up,e=>document.activeElement===e));
    await go('#tc-columns button[type=submit]');
    const layout = ['Item','Source','Currency','Scrips','Details'];
    assert.deepEqual(await headings(),layout);
    assert.equal(new URL(tab.url()).searchParams.has('page'),false);
    assert.equal(new URL(tab.url()).searchParams.get('scrip'),'PurpleGatherers');
    await sorted(-1);
    await tab.waitForSelector('.tc-export');
    await compareRows(tab);
    const item='#tc-filter-fold input[name=q]';
    await tab.type(item,'draft');
    await tab.waitForSelector('.tc-unapplied',{visible:true});
    assert.equal(new URL(await tab.$eval('.tc-export-all',a=>a.href)).searchParams.has('q'),false);
    await tab.click('.tc-unapplied button:last-child');
    assert.equal(await tab.$eval(item,e=>e.value),'');
    await tab.waitForSelector('.tc-unapplied',{hidden:true});
    // An async re-import after replacing the table leaves a visible frame
    // without the row buttons. Check the first complete DOM update.
    await tab.evaluate(()=>{
        const previous=document.querySelector('#tc-trades');
        const observer=new MutationObserver(()=>{
            if(previous.isConnected)return;
            observer.disconnect();
            window.rankingReady=!!document.querySelector('#tc-trades .tc-inspect-open')
                && !!document.querySelector('#tc-trades .tc-list-pick');
        });
        observer.observe(document.querySelector('#tc-page'),{childList:true,subtree:true});
    });
    await go('#tc-trades th[aria-sort] a');
    assert.ok(await tab.evaluate(()=>window.rankingReady),'A refreshed row should be usable immediately');
    assert.equal(await tab.$eval('th[aria-sort]',e=>e.getAttribute('aria-sort')),'ascending');
    assert.ok(await tab.$eval('th[aria-sort] a',a=>a===document.activeElement));
    assert.equal(new URL(await tab.$eval('.tc-tools .tc-mode',a=>a.href)).searchParams.get('dir'),'asc');
    assert.equal(new URL(await tab.$eval('#tc-analysis .tc-title > a',a=>a.href)).searchParams.get('dir'),'asc');
    const first = await sorted(1);
    await go('#tc-results .tc-pager a:last-child');
    assert.deepEqual(await headings(),layout);
    const second = await sorted(1);
    assert.ok(first.at(-1)<=second[0]);
    await tab.goBack();
    await tab.waitForSelector('#tc-results[data-page="1"] .tc-export');
    assert.deepEqual(await sorted(1),first);
    await tab.goForward();
    await tab.waitForSelector('#tc-results[data-page="2"] .tc-export');
    assert.deepEqual(await sorted(1),second);
    assert.ok(await tab.$$eval('#tc-trades tbody tr',rows=>rows.every(row=>
        row.querySelectorAll('.tc-list-pick').length===1 && row.querySelectorAll('.tc-inspect-open').length===1
    )), 'Each refreshed row needs one list picker and one inspector');
    const all = await tab.$eval('.tc-export-all',a=>a.href);
    const response = await fetch(all,{headers:{cookie:'TOPCOAT=1'}});
    assert.equal(response.status,200);
    const lines = (await response.text()).trimEnd().split('\r\n');
    assert.equal(lines.shift(),'Item,Context,Source,Currency,Scrips,Details,Market URL');
    assert.ok(lines.length>first.length);
    // Page export reads exactly the same rendered labels, without sort icons.
    assert.equal(await tab.evaluate(async()=>{
        const {pageCsv}=await import('/static/workspace-analysis.js');
        return pageCsv(document.querySelector('#tc-trades')).split('\r\n')[0];
    }),'"Item","Context","Source","Currency","Scrips","Details","Market URL"');

    await tab.click('#tc-analysis .tc-view-button');
    await tab.waitForSelector('#tc-views input');
    await tab.type('#tc-views input','Gathering layouts');
    await tab.click('#tc-views button[type=submit]');
    await go('#tc-views .tc-view-row a',false);
    assert.deepEqual(await headings(),layout);
    assert.equal(new URL(tab.url()).searchParams.get('dir'),'asc');
    assert.equal(new URL(tab.url()).searchParams.has('page'),false);
    await go('#tc-analysis .tc-controls > button');
    assert.deepEqual(await headings(),layout);
    await tab.waitForSelector('.tc-export');
    await tab.click('.tc-pick');
    for (const key of ['source','currency','amount']) await tab.click(box(key));
    assert.ok(await tab.$eval('#tc-columns button[type=submit]',b=>b.disabled));
    await go('#tc-columns .tc-controls a');
    assert.deepEqual(await headings(),['Item','Source','Cost','Scrips','Gil/scrip','Details']);
    await refreshResults(tab,go);
}

async function refreshResults(tab,go) {
    // Hold a sort response after the server has finished. A newer filter
    // must win, and the previous rows should stay visible in the meantime.
    const hold=async selector=>{
        await tab.evaluate(()=>{
            const send=window.fetch;
            window.fetch=async(...args)=>{
                if(!new Headers(args[1]?.headers||args[0]?.headers).has('X-Ultros-Navigate'))return send(...args);
                window.fetch=send;
                const response=await send(...args);
                await new Promise(resolve=>window.releaseRanking=resolve);
                return response;
            };
        });
        await tab.click(selector);
        await tab.waitForFunction(()=>window.releaseRanking);
    };
    const release=()=>tab.evaluate(async()=>{
        window.releaseRanking();
        delete window.releaseRanking;
        await new Promise(resolve=>requestAnimationFrame(()=>requestAnimationFrame(resolve)));
    });
    const oldTable=await tab.$('#tc-trades');
    await hold('#tc-trades th[aria-sort] a');
    assert.ok(await oldTable.evaluate(el=>el.isConnected && el.getClientRects().length));
    await oldTable.dispose();
    await go('.tc-applied-limits [data-limit=scrip]');
    await release();
    assert.equal(new URL(tab.url()).searchParams.has('scrip'),false);
    assert.equal(await tab.$eval('#tc-filter-fold [name=scrip]',el=>el.value),'');
    assert.equal(await tab.$('.tc-applied-limits [data-limit=scrip]'),null);
    const item='#tc-filter-fold [name=q]';
    const apply='#tc-filter-fold form > button[type=submit]';
    const previous=tab.url();
    await tab.type(item,'undo this');
    await hold(apply);
    await tab.click('.tc-unapplied button:last-child');
    await release();
    assert.equal(tab.url(),previous,'Undo must cancel a pending Apply');
    assert.equal(await tab.$eval(item,el=>el.value),'');
    await tab.type(item,'no-match-for-this-analyzer-check');
    await go(apply);
    assert.equal(await tab.$('#tc-trades'),null);
    await go('[data-limit=q]');
    await tab.waitForSelector('#tc-trades .tc-inspect-open');
    // A bad response must hand the original GET to the browser.
    await tab.evaluate(()=>{
        const send=window.fetch;
        window.fetch=(...args)=>new Headers(args[1]?.headers||args[0]?.headers).has('X-Ultros-Navigate')
            ? Promise.resolve(new Response('<p>Missing ranking</p>')) : send(...args);
    });
    await go('#tc-trades th[aria-sort] a',false);
}

async function noScriptLayout(tab) {
    await tab.click('.tc-pick');
    await tab.click('#tc-columns input[name=metrics][value=cost]');
    await Promise.all([
        tab.waitForNavigation({waitUntil:'load'}),
        tab.click('#tc-columns button[type=submit]'),
    ]);
    assert.deepEqual(await tab.$$eval('#tc-trades thead th',cells=>cells.map(c=>c.textContent.trim())),
        ['Item','Source','Scrips','Gil/scrip','Details']);
    assert.equal(new URL(tab.url()).searchParams.get('scrip'),'PurpleGatherers');
    assert.equal(new URL(tab.url()).searchParams.get('rank'),'amount');
    const clear=new URL(await tab.$eval('#tc-analysis [data-limit=scrip]',a=>a.href));
    assert.equal(clear.searchParams.has('scrip'),false);
    assert.equal(clear.searchParams.get('rank'),'amount');
    assert.equal(clear.searchParams.get('metrics'),new URL(tab.url()).searchParams.getAll('metrics').join(','));
    assert.equal(clear.searchParams.get('page'),'1');
}

// History can be insufficient even when an item has an attractive asking
// price. Compare the actual warning on the same first results in both grids.
async function compareRecipeEvidence(tab, base, world) {
    const path='/recipe-analyzer/'+world+'?job=BSM';
    await tab.goto(new URL(path+'&full=1',base).href,{waitUntil:'domcontentloaded',timeout:90000});
    await tab.waitForFunction(()=>window.finishedHydration,{timeout:120000});
    await tab.waitForSelector('[role=grid] [role=row][aria-rowindex="2"]');
    const classic=await tab.$$eval('[role=grid] [role=row][aria-rowindex]:not([aria-rowindex="1"])',rows=>
        rows.slice(0,10).map(row=>[
            new URL(row.querySelector('img[src*="/static/itemicon/"]').src).pathname.split('/').at(-1),
            !!row.querySelector('[data-listing-evidence=unverified]')
        ]));
    await tab.goto(new URL(path,base).href,{waitUntil:'domcontentloaded',timeout:90000});
    await tab.waitForSelector('#tc-trades tbody tr');
    const current=await tab.$$eval('#tc-trades tbody tr',(rows,count)=>rows.slice(0,count).map(row=>{
        const item=row.querySelector('th');
        const warning=item.querySelector('.tc-caution')?.textContent.includes('Unverified listing')||false;
        if(warning && !row.dataset.note.includes('Check recent sales'))throw Error('Missing price guidance');
        const market = new URL(item.querySelector('a').href);
        const plan = new URL(row.querySelector('td:last-child a').href);
        const quality=market.searchParams.get('quality');
        if(!quality || plan.searchParams.get('output-hq')!==String(quality==='hq'))throw Error('Lost output quality');
        if(plan.searchParams.get('world')!==market.pathname.split('/')[2])throw Error('Lost market');
        return [item.dataset.listItem,warning];
    }),classic.length);
    assert.ok(classic.length);
    assert.deepEqual(current,classic,'Recipe listing evidence and order');
}

// Optional on a populated local market. Pin the classic column order via
// a new browser context in the runner. Match by item and values across
// both grids, independent of virtual scrolling and tied ranks.
async function compareRecipePrices(tab, base, world) {
    await compareRecipeEvidence(tab, base, world);
    let checked=0;
    const sales='revenue=sale-min&window=7';
    const listings='revenue=listing-min&cost-basis=listing-min';
    const cases=[
        'profit=1&revenue=sale-median&cost-basis=sale-avg&window=30',
        'profit=1&'+sales,
        'profit=1&'+listings,
        'profit=1&'+listings+'&hide-suspicious=true',
        'profit=1&'+listings+'&sell-scope=datacenter',
        'profit=1&revenue=sale-median&window=30&sell-scope=region',
        sales,
        sales+'&sort=cost&dir=asc',
    ];
    for (const pricing of cases) {
        const path = '/recipe-analyzer/'+world+'?job=BSM&'+pricing;
        if (process.env.TEST_RANKINGS==='1') {
            checked+=await require('./topcoat-rankings.cjs')(tab,new URL(path,base));
            continue;
        }
        await tab.goto(new URL(path+'&full=1',base).href,{waitUntil:'domcontentloaded',timeout:90000});
        await tab.waitForFunction(()=>window.finishedHydration,{timeout:120000});
        await tab.waitForSelector('[role=row][aria-rowindex="2"]',{timeout:30000});
        const classic=await tab.$$eval('[role=row][aria-rowindex]:not([aria-rowindex="1"])',rows=>rows.map(r=>
            [...r.querySelectorAll('[role=gridcell],[role=cell]')].slice(0,5).map(c=>c.innerText.trim().split('\n')[0])));
        await require('./topcoat-density.cjs').denseResults(tab,
            new URL(path+'&metrics=profit,roi,cost,price',base));
        const current=await tab.evaluate(()=>[...document.querySelectorAll('#tc-trades tbody tr')].map(r=>[r.querySelector('th span').firstChild.textContent.trim(),
                ...[...r.cells].slice(1,-1).map(c=>c.textContent.trim())]));
        assert.ok(classic.length && current.length, 'TEST_PRICING needs a seeded market');
        let matches=0;
        for (const values of classic) {
            const sameItem=current.filter(r=>r[0]===values[0]);
            if (!sameItem.length) continue;
            assert.ok(sameItem.some(r=>JSON.stringify(r)===JSON.stringify(values)),
                pricing+' '+JSON.stringify({classic:values,current:sameItem}));
            matches++;
        }
        assert.ok(matches, 'No shared priced recipes for '+pricing);
        checked+=matches;
    }
    if (process.env.TEST_RANKINGS==='1' && process.env.TEST_SPARSE_WORLD) {
        const world=encodeURIComponent(process.env.TEST_SPARSE_WORLD);
        const path='/recipe-analyzer/'+world+'?v=1&job=BSM&buy-scope=world&sell-scope=datacenter&profit=1&'+listings;
        const url=new URL(path,base);
        // Classic always keeps partial costs. Explicitly opt into them in the beta.
        url.searchParams.set('partial','1');
        checked+=await require('./topcoat-rankings.cjs')(tab,url);
    }
    console.log('Matched classic pricing for',checked,'recipe rows');
}

module.exports={exerciseLayout,noScriptLayout,compareRecipePrices,compareRecipeEvidence};
