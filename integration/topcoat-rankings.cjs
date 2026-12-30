'use strict';
// Optional deeper comparison for TEST_PRICING on a stable local fixture.
// Read every virtualized row in classic, then follow the actual beta links.
// Never manufacture a missing link by editing the page number in the test.
const assert = require('node:assert/strict');
const {denseResults} = require('./topcoat-density.cjs');

// The default virtualized grids use different cell orders. Name each metric
// once so the server table requests precisely the same columns for comparison.
const reports = {
    'venture-analyzer': {item:0, fields:{value:1,price:2,average:3,level:5}},
    'scrip-sources': {item:0, fields:{'market-subject':1,efficiency:2,amount:3,cost:4}},
    'vendor-resale': {item:1, fields:{profit:2,roi:3,cost:4,price:5}},
    'leve-analyzer': {item:0, turnIn:true, fields:{profit:1,reward:2,cost:3,average:4,level:6}},
    'vendor-sell': {item:1, fields:{quality:0,'market-world':2,listing:3,tax:4,price:5,profit:6,roi:7}},
    'fc-crafting-analyzer': {item:0, fields:{profit:1,roi:2,cost:3,price:4}},
    'trends': {item:0, fields:{quality:1,price:3,vwap:4,pct_change:5}}
};
async function classicRows(tab, url, trades, report) {
    const full = new URL(url);
    if(!trades) full.searchParams.delete('partial');
    full.searchParams.set('full','1');
    const response = await tab.goto(full.href,{waitUntil:'domcontentloaded',timeout:90000});
    assert.equal(response.status(),200,full.href);
    assert.equal(response.headers()['x-ultros-renderer'],'leptos');
    await tab.waitForFunction(()=>window.finishedHydration,{timeout:120000});
    await tab.waitForSelector('[role=grid] [role=row][aria-rowindex="2"]',{timeout:30000});
    await tab.waitForFunction(()=>![...document.querySelectorAll('p[role=status]')]
        .some(p=>p.textContent.includes('Loading sale prices')),{timeout:45000});
    assert.equal(new URL(tab.url()).pathname,url.pathname);
    return tab.evaluate(async (trades,report)=>{
        const grid = document.querySelector('[role=grid]');
        const count = Number(grid.getAttribute('aria-rowcount'))-1;
        const rows = [];
        for(let i=0;i<count;i++){
            const find = ()=>grid.querySelector('[role=row][aria-rowindex="'+(i+2)+'"]');
            let row = find();
            if(!row){
                const visible = grid.querySelector('.virtual-grid-row[aria-rowindex]');
                grid.scrollTop = i*visible.getBoundingClientRect().height;
                for(let frame=0;frame<100 && !row;frame++){
                    await new Promise(resolve=>requestAnimationFrame(resolve));
                    row = find();
                }
            }
            if(!row) throw Error('Missing classic rank '+(i+1)+' of '+count);
            const cells = [...row.querySelectorAll('[role=gridcell],[role=cell]')]
                .map(c=>c.innerText.trim().split('\n')[0]);
            const icon=row.querySelector('img[src*="/static/itemicon/"]');
            const itemId=icon && new URL(icon.src).pathname.split('/').at(-1);
            if(!itemId || !/^\d+$/.test(itemId))throw Error('Missing classic item ID at rank '+(i+1));
            if (report) {
                const name = cells[report.item].replace(/\s*×\s*\d+$/,'');
                rows.push([name,...Object.entries(report.fields).map(([name,index])=>{
                    const cell=cells[index];
                    if (name==='level') return cell.match(/\d+/)[0];
                    if (name==='quality' && !cell) return 'NQ';
                    if (name==='pct_change' && cell==='—') return '+0.0%';
                    return cell;
                })]);
                if(report.turnIn) rows.at(-1).push(cells[report.item].match(/×\s*(\d+)$/)?.[1]);
            } else rows.push(trades ? [cells[1],cells[0] || 'NQ',...cells.slice(2)] : cells.slice(0,5));
            // Local test markets can include unnamed game rows. Compare
            // their actual IDs too, even when the display name is absent.
            const values=rows.at(-1);
            if(!report && !trades){
                // Tied recipes can share an item and every displayed price.
                const plan=row.querySelector('a[href*="/recipe/"]');
                const name=plan.querySelector('span[title]').textContent.trim();
                values[0]=name==='Unknown Item'?'':name;
                values.push(new URL(plan.href).pathname,!!row.querySelector('[data-listing-evidence=unverified]'));
            }
            if(!values[0])values[0]='#'+itemId;
            values.push(itemId);
        }
        if(Number(grid.getAttribute('aria-rowcount'))-1!==rows.length) throw Error('Classic row count changed');
        return rows;
    },trades,report);
}

// Equal results alone cannot prove a setting survived when two markets or
// windows happen to yield the same prices on the fixture.
async function checkRecipeFilters(tab,url) {
    const form=await tab.$eval('#tc-filters',node=>Object.fromEntries(new FormData(node)));
    const q=url.searchParams;
    assert.equal(form.world,decodeURIComponent(url.pathname.split('/')[2]),'Recipe market');
    const settings={suspicious:q.get('hide-suspicious')==='true'?'0':'1'};
    assert.equal(form.suspicious ?? '0',settings.suspicious,'Show flagged recipes');
    for(const key of ['job','profit','window','cost-basis','revenue','sell-scope','partial','dir','sort','buy-scope']){
        if(!q.has(key))continue;
        const name=key==='sort'?'rank':key==='buy-scope'?'buy':key;
        settings[name]=q.get(key);
        assert.equal(form[name],settings[name],url.search+' '+key);
    }
    return settings;
}

async function betaRows(tab, url, trades, report) {
    const beta = new URL(url);
    const tool = url.pathname.split('/')[1];
    // Classic includes incomplete ingredient costs in filtered views too.
    if(tool==='recipe-analyzer') beta.searchParams.set('partial','1');
    const fields = report ? Object.keys(report.fields) : ['profit','roi','cost','price'];
    if(!trades) beta.searchParams.set('metrics',fields.join(','));
    await denseResults(tab,beta);
    assert.equal(new URL(tab.url()).pathname,url.pathname);
    const settings=tool==='recipe-analyzer'?await checkRecipeFilters(tab,beta):{};
    if(tool==='scrip-sources') settings.buy=url.searchParams.get('market-scope') || 'region';
    const aliases={'last-sold':'last_sale','hop-gain':'travel','sales-per-day':'sales_per_day'};
    const rules=Object.entries(JSON.parse(url.searchParams.get('gf') || '{}'))
        .map(([key,rule])=>[aliases[key] || key,rule]);
    if(tool==='trends' && url.searchParams.has('min_sales'))
        rules.push(['sales_count',{op:'gte',value:url.searchParams.get('min_sales')}]);
    return tab.evaluate(async (trades,columns,tool,rules,settings)=>{
        if (trades) columns = ['quality','profit','profit_per_day','roi','cost','price','source'];
        const total = doc=>Number.parseInt(doc.querySelector('#tc-results h2').textContent.replaceAll(',',''),10);
        const count = total(document);
        const rows = [];
        const recipe = tool==='recipe-analyzer';
        const offers = new Set();
        let doc = document;
        for(let page=1;;page++){
            if(total(doc)!==count) throw Error('Beta count changed on page '+page);
            const results=doc.querySelector('#tc-results');
            if(results.dataset.tool!==tool || Number(results.dataset.page)!==page)
                throw Error('Expected '+tool+' page '+page);
            const gf=doc.querySelector('#tc-filters [name=gf]')?.value ?? null;
            const applied=JSON.parse(gf || '{}');
            for(const [key,rule] of rules){
                if(applied[key]?.op!==rule.op || applied[key].value!==rule.value)
                    throw Error('Lost '+key+' filter on '+tool+' page '+page);
            }
            const slice = [...doc.querySelectorAll('#tc-trades tbody tr')];
            if(!slice.length) throw Error('No rows on page '+page);
            for(const row of slice){
                if(recipe && row.querySelector('[data-field="profit"]').textContent.trim()==='—'){
                    if(!row.querySelector('th').textContent.includes('No sales in window'))
                        throw Error('Missing explanation for unpriced recipe on page '+page);
                }
                const itemId=row.querySelector('th').dataset.listItem;
                if(!/^\d+$/.test(itemId))throw Error('Missing beta item ID at rank '+(rows.length+1));
                const node=row.querySelector('th span').firstChild;
                const name=node?.nodeType===Node.TEXT_NODE ? node.textContent.trim() : '';
                rows.push([name || '#'+itemId,...columns.map(k=>{
                    const value=row.querySelector('[data-field="'+k+'"]').textContent.trim().replace(/^−(?=\d)/,'-');
                    // Classic displays a dash for both signs of a change that rounds to zero.
                    return k==='pct_change' && value==='-0.0%' ? '+0.0%' : value;
                }),itemId]);
                if(recipe){
                    const plan=row.querySelector('td:last-child a[href^="/recipe/"]');
                    const warning=row.querySelector('th .tc-caution')?.textContent || '';
                    rows.at(-1).splice(-1,0,new URL(plan.getAttribute('href'),location.href).pathname,
                        warning.includes('Unverified listing'));
                }
                if(tool==='leve-analyzer'){
                    // This layout omits the Required column. The picker still needs the full turn-in.
                    const quantity=row.querySelector('th').dataset.listQuantity;
                    if(!(Number(quantity)>0)) throw Error('Missing leve quantity for '+itemId);
                    rows.at(-1).splice(-1,0,quantity);
                }
                if(tool==='scrip-sources'){
                    if(offers.has(itemId)) throw Error('Duplicate scrip item '+itemId);
                    offers.add(itemId);
                    const plan=row.querySelector('td:last-child a[href^="/recipe/"]');
                    if(plan){
                        const options=new URL(plan.getAttribute('href'),location.href).searchParams;
                        if(options.get('buy-scope')!==(settings.buy==='connected'?'region':settings.buy) ||
                            options.get('world')!==decodeURIComponent(location.pathname.split('/')[2]) ||
                            options.get('shards-exclude')!=='false' || options.get('include-vendors')!=='false')
                            throw Error('Lost scrip shopping options for '+itemId);
                        const batch=JSON.parse(row.querySelector('.tc-list-batch').dataset.listItems);
                        const input=row.querySelector('[data-field="market-subject"] [data-list-item]');
                        if(!input?.querySelector('.tc-list-pick') || !input.querySelector('.tc-copy-row') ||
                            !batch.some(([id])=>String(id)===input.dataset.listItem) ||
                            row.querySelector('th .tc-list-pick') || !batch.length ||
                            batch.some(([id,n])=>String(id)===itemId || n<=0))
                            throw Error('Invalid scrip ingredient action for '+itemId);
                    }
                }
            }
            const pager = doc.querySelector('#tc-results .tc-pager');
            const link = rel=>{
                const name = rel==='prev' ? 'Previous' : 'Next';
                const control = [...(pager?.querySelectorAll('a') || [])]
                    .find(a=>(a.getAttribute('aria-label') || a.textContent).includes(name));
                const href = control?.getAttribute('href');
                if(!href) return;
                const target = new URL(href,location.href);
                if(target.origin!==location.origin || target.pathname!==location.pathname)
                    throw Error('Unexpected pagination target on page '+page);
                if(target.searchParams.get('gf')!==gf)
                    throw Error('Changed filters in '+rel+' link on '+tool+' page '+page);
                for(const [key,value] of Object.entries(settings)){
                    if(target.searchParams.get(key)!==value)
                        throw Error('Changed '+key+' in '+rel+' link on '+tool+' page '+page);
                }
                return target;
            };
            const previous = link('prev');
            const next = link('next');
            if(page>1 ? previous?.searchParams.get('page')!==String(page-1) : previous)
                throw Error('Incorrect Previous link on page '+page);
            if(rows.length===count && !next) break;
            if(rows.length>=count || next?.searchParams.get('page')!==String(page+1))
                throw Error('Incorrect Next link after '+rows.length+' of '+count+' rows');
            const response = await fetch(next,{redirect:'error',signal:AbortSignal.timeout(30000)});
            if(!response.ok || response.headers.get('x-ultros-renderer')!=='server')
                throw Error('Expected server HTML on page '+(page+1));
            doc = new DOMParser().parseFromString(await response.text(),'text/html');
        }
        return rows;
    },trades,fields,tool,rules,settings);
}

// A thin book has no seven-day rollup. Its fallback rate uses the time
// elapsed since the oldest recent sale. Bracket classic with two reads so
// the only allowed variation is a measured change in that projection.
async function compareRanking(tab, url) {
    const trades = url.pathname.startsWith('/flip-finder/');
    const before = trades && await betaRows(tab,url,true);
    const report = reports[url.pathname.split('/')[1]];
    const classic = await classicRows(tab,url,trades,report);
    const after = await betaRows(tab,url,trades,report);
    const label = url.pathname + url.search;
    assert.ok(classic.length>0,'Seed a market for '+label);
    assert.equal(after.length,classic.length,label+' count');
    if(trades) assert.equal(before.length,classic.length,label+' initial count');
    let elapsed = 0;
    for(const [i,row] of classic.entries()){
        const rank = label+' #'+(i+1);
        if(trades){
            const perDay = r=>Number(r[3].replaceAll(',',''));
            const first = perDay(before[i]), last = perDay(after[i]), value = perDay(row);
            assert.ok([first,value,last].every(Number.isInteger) &&
                value>=Math.min(first,last) && value<=Math.max(first,last),
                rank+' daily profit '+JSON.stringify({first,value,last}));
            if(first!==last) elapsed++;
            const stable = r=>r.filter((_,index)=>index!==3);
            assert.deepEqual(stable(before[i]),stable(row),rank+' before');
            assert.deepEqual(stable(after[i]),stable(row),rank+' after');
        }else assert.deepEqual(after[i],row,rank);
    }
    console.log('Matched all',classic.length,'rows for',label,
        report ? '' : trades ? '('+elapsed+' daily estimates changed with time)' :
            '('+classic.filter(row=>row[1]==='—').length+' without sales)');
    return classic.length;
}

module.exports = compareRanking;
module.exports.checkRecipeFilters = checkRecipeFilters;
module.exports.compareTools = async (tab,base,world)=>{
    const rule = (key,op,value) => '&gf='+encodeURIComponent(JSON.stringify({[key]:{op,value}}));
    const priced = 'job=BSM&profit=1&revenue=listing-min&cost-basis=listing-min';
    const travel = priced+'&buy-scope=region&sell-scope=datacenter';
    const now = Math.floor(Date.now()/1000);
    for (const [tool,query] of [
        ['venture-analyzer','jobs=BTN,MIN&sort=level&dir=desc'],
        ['venture-analyzer','jobs=MIN&sort=avg-price&dir=asc'],
        ['scrip-sources','job=Blacksmith&sort=efficiency'],
        ['scrip-sources','job=Blacksmith&sort=amount&dir=desc'],
        ['vendor-resale','sort=roi&tax=false&roi=1000'],
        ['vendor-resale','sort=vendor-price&dir=asc&roi=1000&tax=true'],
        ['leve-analyzer','job=BSM&sort=level&dir=desc'],
        ['leve-analyzer','job=BSM&sort=cost&dir=asc'],
        ['leve-analyzer','job=BSM&sort=profit&market-scope=world'],
        ['scrip-sources','job=Blacksmith&sort=efficiency&market-scope=datacenter'],
        ['venture-analyzer','jobs=MIN&sort=profit&market-scope=world'],
        ['leve-analyzer','job=BSM&sort=cost&dir=asc&market-scope=connected'],
        ['scrip-sources','job=Blacksmith&sort=efficiency&market-scope=connected'],
        ['scrip-sources','job=Blacksmith&sort=efficiency&market-scope=connected&Oceania=false'],
        ['vendor-sell','sort=profit&category=48'],
        // Many results share a margin, even across pages. Descending
        // metrics retain the grid's ascending (item ID, quality) ties.
        ['vendor-sell','sort=margin&category=48&dir=desc'],
        ['vendor-sell','sort=tax&category=48&dir=desc&market-scope=datacenter'],
        ['vendor-sell','sort=margin&dir=asc&market-scope=world&profit=0'],
        ['vendor-sell','sort=listing&market-scope=connected&profit=1'],
        ['vendor-sell','sort=listing&dir=asc&profit=0'+rule('listing','lt','2000')],
        // Use Classic field names. The server must preserve both types of
        // time window, and a strict comparison must exclude non-numeric trips.
        ['recipe-analyzer',priced+rule('last-sold','range','-7d,')],
        ['recipe-analyzer',priced+rule('last-sold','range',(now-10*86400)+','+now)],
        ['recipe-analyzer',travel+rule('hop-gain','lt','1000')],
        ['fc-crafting-analyzer','sort=profit'],
        ['fc-crafting-analyzer','sort=cost&dir=desc&market-scope=datacenter&shards-exclude=false'],
        ['fc-crafting-analyzer','sort=roi&market-scope=connected'],
        ['trends','sort=units&window=30'],
        ['trends','sort=pct&window=7&dir=asc&show_suspicious=false'],
        ['trends','sort=spd&window=30&min_sales=2'],
        // 13 sales in 30 days displays as 0.43 but clears a 0.432 threshold.
        ['trends','sort=units&window=30'+rule('sales-per-day','gte','0.432')]
    ]) {
        await compareRanking(tab,new URL('/'+tool+'/'+world+'?v=1&'+query,base));
    }
    if (process.env.TEST_SPARSE_WORLD) {
        // On the sparse world, some crafts only have a price after travelling.
        const sparse=encodeURIComponent(process.env.TEST_SPARSE_WORLD);
        const query=travel+rule('hop-gain','eq','needed');
        await compareRanking(tab,new URL('/recipe-analyzer/'+sparse+'?v=1&'+query,base));
    }
};
