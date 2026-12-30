// Real server, real browser. Gathered scrip rows come from the game pack,
// so the column, ranking and paging checks run even on a new market.
const assert = require('node:assert/strict');
const {showTable, choose, findItem} = require('./topcoat-phone-controls.cjs');
const followPage = require('./topcoat-follow.cjs');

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
    const ready = () => tab.waitForSelector('#tc-analysis .tc-title button[aria-haspopup=dialog]');
    const go = async (selector, allowRuntime=true) => {
        await followPage(tab,selector,allowRuntime);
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
    const item='#tc-filters input[name=q]';
    await tab.type(item,'draft');
    // Text waits for Enter, or for the button that appears beside it.
    await tab.waitForSelector('.tc-bar-go',{visible:true});
    assert.equal(new URL(await tab.$eval('.tc-export-all',a=>a.href)).searchParams.has('q'),false);
    for (let i=0; i<5; i++) await tab.keyboard.press('Backspace');
    assert.equal(await tab.$eval(item,e=>e.value),'');
    await tab.waitForSelector('.tc-bar-go',{hidden:true});
    await go('#tc-trades th[aria-sort] a');
    await tab.waitForSelector('#tc-trades .tc-inspect-open');
    await tab.waitForSelector('#tc-trades .tc-list-pick');
    assert.equal(await tab.$eval('th[aria-sort]',e=>e.getAttribute('aria-sort')),'ascending');
    assert.ok(await tab.$('th[aria-sort] a[data-topcoat-link]'));
    assert.equal(new URL(await tab.$eval('.tc-tools .tc-mode',a=>a.href)).searchParams.get('dir'),'asc');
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
    await go('#tc-views .tc-view-row a');
    assert.deepEqual(await headings(),layout);
    assert.equal(new URL(tab.url()).searchParams.get('dir'),'asc');
    assert.equal(new URL(tab.url()).searchParams.has('page'),false);
    for (const scrip of ['','PurpleGatherers']) {
        await choose(tab,'scrip',scrip);
        await ready();
        assert.deepEqual(await headings(),layout);
    }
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
                if(!new Headers(args[1]?.headers||args[0]?.headers).has('X-Topcoat-Runtime'))return send(...args);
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
    await choose(tab,'scrip','');
    await release();
    assert.equal(new URL(tab.url()).searchParams.get('scrip'),'');
    assert.equal(await tab.$eval('#tc-filters [name=scrip]',el=>el.value),'');
    await tab.type('#tc-filters [name=q]','no-match-for-this-analyzer-check');
    await go('.tc-bar-go');
    assert.equal(await tab.$('#tc-trades'),null);
    await findItem(tab,'');
    await tab.waitForSelector('#tc-trades .tc-inspect-open');
    // A bad response must hand the original GET to the browser.
    await tab.evaluate(()=>{
        const send=window.fetch;
        window.fetch=(...args)=>new Headers(args[1]?.headers||args[0]?.headers).has('X-Topcoat-Runtime')
            ? Promise.resolve(new Response('<p>Missing ranking</p>')) : send(...args);
    });
    await go('#tc-trades th[aria-sort] a',false);
}

async function noScriptLayout(tab) {
    await showTable(tab);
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
    // The bar submits every choice, so changing one keeps the rest.
    await tab.select('#tc-filters [name=scrip]','');
    const metrics=new URL(tab.url()).searchParams.getAll('metrics').join(',');
    await Promise.all([
        tab.waitForNavigation({waitUntil:'load'}),
        tab.click('.tc-bar-go'),
    ]);
    const next=new URL(tab.url()).searchParams;
    assert.equal(next.get('scrip')||'','');
    assert.equal(next.get('rank'),'amount');
    assert.equal(next.get('metrics'),metrics);
}

function recipeUrl(base, world, pricing) {
    const url=new URL('/recipe-analyzer/'+world+'?v=1&job=BSM&'+pricing,base);
    if(!url.searchParams.has('hide-suspicious'))url.searchParams.set('hide-suspicious','false');
    // Classic always includes partial ingredient costs. Its URL omits this flag.
    url.searchParams.set('partial','1');
    return url;
}

// Compare the entire rendered Classic prefix at its actual ranks. Different
// recipes can produce the same item, even at the same price.
async function compareRecipeEvidence(tab, base, world, pricing='revenue=listing-min&window=7') {
    const url=recipeUrl(base,world,pricing);
    const full=new URL(url);
    full.searchParams.delete('partial');
    full.searchParams.set('full','1');
    const response=await tab.goto(full.href,{waitUntil:'domcontentloaded',timeout:90000});
    assert.equal(response.status(),200,pricing);
    assert.equal(response.headers()['x-ultros-renderer'],'leptos',pricing);
    await tab.waitForFunction(()=>window.finishedHydration,{timeout:120000});
    await tab.waitForFunction(()=>document.querySelector('[role=grid] [role=row][aria-rowindex="2"]') &&
        ![...document.querySelectorAll('p[role=status]')].some(p=>p.textContent.includes('Loading sale prices')),
    {timeout:45000});
    const fields=['profit','roi','cost','price'];
    const classic=await tab.$eval('[role=grid]',(grid,fields)=>({
        count:Number(grid.getAttribute('aria-rowcount'))-1,
        rows:[...grid.querySelectorAll('[role=row][aria-rowindex]:not([aria-rowindex="1"])')].map(row=>{
            const plan=row.querySelector('a[href*="/recipe/"]');
            const item=row.querySelector('[data-item-actions]').dataset.itemActions;
            const name=plan.querySelector('span[title]').textContent.trim();
            return {
                rank:Number(row.getAttribute('aria-rowindex'))-1,
                recipe:new URL(plan.href).pathname,item,name:!name||name==='Unknown Item'?'#'+item:name,
                unverified:!!row.querySelector('[data-listing-evidence=unverified]'),
                values:fields.map(key=>row.querySelector('[data-column="'+key+'"]').innerText.trim().split('\n')[0])
            };
        })
    }),fields);
    url.searchParams.set('metrics',fields.join(','));
    await require('./topcoat-density.cjs').denseResults(tab,url);
    await require('./topcoat-rankings.cjs').checkRecipeFilters(tab,url);
    const hide=url.searchParams.get('hide-suspicious')==='true';
    const current=await tab.$eval('#tc-results',(results,fields,hide)=>({
        count:parseInt(results.querySelector('h2').textContent.replaceAll(',',''),10),
        rows:[...results.querySelectorAll('#tc-trades tbody tr')].map((row,i)=>{
            const item=row.querySelector('th');
            const warning=item.querySelector('.tc-caution')?.textContent||'';
            const unverified=warning.includes('Unverified listing');
            if(unverified && !row.dataset.note.includes('Check recent sales'))throw Error('Missing price guidance');
            if(hide && warning.includes('Unusually high listing'))throw Error('Flagged listing at rank '+(i+1));
            const market=new URL(item.querySelector('a').href);
            const plan=new URL(row.querySelector('td:last-child a').href);
            const quality=market.searchParams.get('quality');
            if(!['hq','nq'].includes(quality) || plan.searchParams.get('output-hq')!==String(quality==='hq'))throw Error('Lost output quality');
            if(plan.searchParams.get('world')!==decodeURIComponent(market.pathname.split('/')[2]))throw Error('Lost market');
            return {
                rank:i+1,recipe:plan.pathname,item:item.dataset.listItem,
                name:item.querySelector('a span').firstChild.textContent.trim(),unverified,
                values:fields.map(key=>row.querySelector('[data-field="'+key+'"]').textContent.trim().replace(/^−(?=\d)/,'-'))
            };
        })
    }),fields,hide);
    assert.ok(classic.count>0 && classic.rows.length>=Math.min(classic.count,10),'TEST_PRICING needs a populated grid for '+pricing);
    assert.equal(current.count,classic.count,pricing+' total');
    assert.equal(current.rows.length,Math.min(classic.count,40),pricing+' first page');
    const prefix=classic.rows.slice(0,current.rows.length);
    for(const [i,row] of prefix.entries()){
        assert.deepEqual(current.rows[i],row,pricing+' rank '+(i+1)+' '+JSON.stringify({classic:row,beta:current.rows[i]}));
    }
    return prefix.length;
}

// Keep the warning checks in both modes. The regional filter must consult
// the selected 30-day history even though revenue comes from a listing.
async function compareRecipePrices(tab, base, world) {
    let checked=await compareRecipeEvidence(tab,base,world);
    const sales='revenue=sale-min&window=7';
    const listings='revenue=listing-min&cost-basis=listing-min';
    checked+=await compareRecipeEvidence(tab,base,world,listings+'&sell-scope=region&window=30&hide-suspicious=true');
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
        if (process.env.TEST_RANKINGS==='1') {
            checked+=await require('./topcoat-rankings.cjs')(tab,recipeUrl(base,world,pricing));
        } else {
            checked+=await compareRecipeEvidence(tab,base,world,pricing);
        }
    }
    if (process.env.TEST_RANKINGS==='1' && process.env.TEST_SPARSE_WORLD) {
        const world=encodeURIComponent(process.env.TEST_SPARSE_WORLD);
        const url=recipeUrl(base,world,'buy-scope=world&sell-scope=datacenter&profit=1&'+listings);
        checked+=await require('./topcoat-rankings.cjs')(tab,url);
    }
    console.log('Matched classic pricing for',checked,'recipe rows');
}

module.exports={exerciseLayout,noScriptLayout,compareRecipePrices,compareRecipeEvidence};
