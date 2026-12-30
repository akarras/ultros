// Exercise the real table adapters in Chrome with a deterministic ranking.
// No database, external assets or running application required.
'use strict';
const assert = require('node:assert/strict');
const fs = require('node:fs');
const {join} = require('node:path');
const puppeteer = require('puppeteer');

const item = Array.from({length:400}, (_,i) => i + 1);
const coded = (...d) => ({d, i:d.length === 1 ? undefined : item.map(n => (n-1) % d.length)});
const CHARTS = ['market-trend-7','market-drift-7','market-floor-30'];
const COLUMNS = [
    {key:'best', label:'Score', unit:'number', format:'whole', n:item.map(n => 401-n)},
    {key:'cost', label:'Buy', unit:'number', format:'whole', asc:true, n:item.map(n => n+5000)},
    {key:'confidence', label:'Confidence', unit:'text', text:coded('Medium','Low','High'), n:item.map(n => [3,2,1][n%3])},
    {key:'profit_per_day', label:'Profit/day', unit:'number', format:'whole', n:item.map(n => n*10)},
    {key:'sold', label:'Last sold', unit:'time', asc:true, format:'time', n:item.map(n => n*3600)},
    ...CHARTS.map(key => ({key, label:key, unit:'none', text:coded('')})),
];
const BASE = ['best','cost','confidence'];
const cells = keys => keys.map(key => ({...COLUMNS.find(col => col.key === key), class:coded('')}));
// The server sends the columns it was asked for, in that order.
function ranking(snapshot, metrics, items = item) {
    return {
        snapshot, rank:'best', asc:false, item:items, name:coded(...item.map(n => 'Item ' + n)),
        href:coded('/item/Gilgamesh/{}'), action:coded('/item/Gilgamesh/{}?compare-buy-from=Siren&quality=nq'),
        note:item.map(String), warning:coded(''), quality:coded('nq'), meta:coded('NQ · Siren'),
        verb:coded('Verify trade'), cols:cells(metrics),
    };
}

function page(metrics) {
    const cols = metrics.map(key => COLUMNS.find(col => col.key === key));
    const picks = [...cols, ...COLUMNS.filter(col => !metrics.includes(col.key))];
    const view = 'world=Gilgamesh&scan=all&rank=best&metrics=' + metrics.join(',');
    return `<!doctype html><html lang="en"><meta name="viewport" content="width=device-width"><style>
    #tc-table-page{height:320px;overflow:auto}tbody tr{height:44px}td,th{white-space:nowrap}
    .tc-sizer{visibility:collapse}.tc-space td{padding:0}.tc-spark{width:100px;height:25px}
    #tc-columns{margin:auto 0 auto auto}#tc-columns:not(.tc-sizing) .tc-size-field{display:none}
    </style><div id="tc-page"><section id="tc-results" data-tool="flip-finder" data-page="1" data-board="/board?${view}">
    <div class="tc-title"><h2>400 matches</h2><button class="tc-pick" popovertarget="tc-columns">Columns</button>
    <button id="tc-live-flips" hidden data-world="Gilgamesh">Live prices</button><a class="tc-export-all" href="/export.csv?${view}"></a></div>
    <div id="tc-flip-status" hidden><span></span></div>
    <div id="tc-column-menu" popover><button value="fit">Fit</button><button value="right">Right</button><button value="hide">Hide</button></div>
    <div class="tc-column-panel"><form id="tc-columns" method="get" data-tc-browse="true" popover="auto">
    <input type="hidden" name="world" value="Gilgamesh"><input type="hidden" name="scan" value="all"><input type="hidden" name="rank" value="best">
    <input type="hidden" name="col-widths" value="" disabled>
    <button type="button" id="tc-size-toggle" onclick="this.form.classList.toggle('tc-sizing')">Widths</button><input type="search" id="tc-col-find">
    <template id="tc-col-move"><button type="button" data-move="up">Up</button><button type="button" data-move="down">Down</button></template>
    <template id="tc-width-input"><input type="number" min="60" max="800" class="tc-size-field"></template>
    <button type="button" id="tc-size-reset">Reset all</button><button type="button" id="tc-adjust-widths" hidden>Resize on table</button>
    <div class="tc-col tc-size-first"><label for="tc-size-item">Item</label></div>
    <div class="tc-col-choices">${picks.map((c,i) => '<div class="tc-col"><label><input type="checkbox" name="metrics" value="'+c.key+'"'+(i < cols.length ? ' checked' : '')+'>'+c.label+'</label></div>').join('')}</div>
    <span role="status" id="tc-col-status"></span><button type="submit">Apply</button></form></div>
    <div id="tc-table-page" tabindex="0"><table id="tc-trades"><thead><tr>
    <th data-width-key="item"><a href="?rank=item">Item</a></th>
    ${cols.map(c => '<th data-width-key="'+c.key+'" data-rank-label="'+c.label+'">'+(c.unit === 'none' ? c.label : '<a href="?rank='+c.key+'">'+c.label+'</a>')+'</th>').join('')}
    <th>Details</th></tr></thead><tbody>
    <tr><th><a><img><span>Example</span></a></th>${cols.map(c => '<td data-field="'+c.key+'"></td>').join('')}<td><div class="tc-result-actions"><a>Verify</a></div></td></tr>
    </tbody></table></div></section></div><script type="module">
    import {setupTables} from '/workspace-tables.js';
    const one = (s,root=document) => root.querySelector(s), all = (s,root=document) => [...root.querySelectorAll(s)];
    const el = (tag,text='',className='') => Object.assign(document.createElement(tag),{textContent:text,className});
    const controller = window.pageController = new AbortController(), signal=controller.signal;
    window.WebSocket = class {
        static OPEN=1;
        constructor(){window.socket=this;this.readyState=1;setTimeout(()=>this.onopen?.(),0)}
        send(message){window.subscription=JSON.parse(message).AddSubscribe;this.onmessage({data:'{"Subscribed":{"subscription_id":1}}'})}
        close(){this.readyState=3}
    };
    // As much of Topcoat's runtime as the picker uses.
    let running;
    const runtime = {
        signal(value){const seen=new Set();const read=()=>{if(running)seen.add(running);return value};read.set=next=>{value=next;for(const run of [...seen])run()};return read},
        effect(work){const run=()=>{const outer=running;running=run;try{work()}finally{running=outer}};run()},
        send(node,name,data){node.dataset[name]=data}, mount(){}, flush(){},
    };
    setupTables({one,all,el,signal,revision:'',state:async()=>runtime},()=>({lifetime:signal,source:{
        prepare(row){row.tabIndex=0},changed(){},adopt(board){Object.assign(this,board)},redraw(){window.redrawn=(window.redrawn||0)+1}
    }}));
    </script></html>`;
}

async function run() {
    const browser = await puppeteer.launch({headless:true,executablePath:process.env.CHROMIUM || undefined, args:['--no-sandbox']});
    try {
        const tab = await browser.newPage(), errors = [], requests = [], batches = [], boards = [];
        tab.setDefaultTimeout(10000);
        await tab.setViewport({width:1400,height:800});
        tab.on('pageerror', err => errors.push(err.message));
        await tab.setRequestInterception(true);
        let metrics = BASE, items = item, extra = {}, price = 6000, snapshot = 'a', answer = respond => respond();
        tab.on('request', req => {
            const {pathname, searchParams} = new URL(req.url());
            requests.push(pathname);
            const json = data => req.respond({contentType:'application/json',body:JSON.stringify(data)});
            if (pathname === '/') return req.respond({contentType:'text/html',body:page(metrics)});
            if (pathname === '/board') {
                const wanted = searchParams.get('metrics').split(','), only = searchParams.get('only')?.split(',') || [];
                boards.push(wanted);
                // While the server still has that ranking it sends the rest.
                return answer(() => json(only.length && searchParams.get('snapshot') === snapshot
                    ? {snapshot, warning:coded('',' · Limited history'), cols:cells(only)} : {...ranking(snapshot, wanted, items), ...extra}), () => req.respond({status:503}));
            }
            if (pathname === '/workspace-runtime.js') return req.respond({contentType:'text/javascript',body:'export const visit = path => window.visitPath = path;'});
            if (/^\/workspace-[a-z-]+\.js$/.test(pathname)) return req.respond({
                contentType:'text/javascript', body:fs.readFileSync(join(__dirname,'../ultros/static',pathname),'utf8')
            });
            if (pathname === '/market-beta/flip-finder/visible') {
                const body = JSON.parse(req.postData());
                batches.push(body);
                if (body.quotes) return json(body.quotes.map(route => [...route,price,3,7800]));
                const line = {points:'0,10 120,20',prices:'10,0,8',class:'tc-loss',delta:'-20.0%',url:'/item/Gilgamesh/1',summary:'Sales'};
                return json(body.charts.map(pair => [...pair,line,line]));
            }
            return req.respond({status:204});
        });
        const loaded = async () => {
            await tab.goto('http://flip.test/');
            await tab.waitForSelector('#tc-results[data-live]');
        };
        await loaded();
        assert.ok(!requests.some(path => /workspace-(flip|live)/.test(path)));
        assert.equal(batches.length,0);
        await tab.click('th[data-width-key="confidence"] a');
        assert.equal(await tab.$eval('tbody tr td[data-field="confidence"]', td => td.textContent),'High');
        const query = () => tab.evaluate(() => Object.fromEntries(new URLSearchParams(location.search)));
        const heads = () => tab.$$eval('thead tr:first-child th[data-width-key]', cells => cells.slice(1).map(th => th.dataset.widthKey));
        const menu = async (key, action) => {
            await tab.click('th[data-width-key="' + key + '"]',{button:'right'});
            await tab.waitForSelector('#tc-column-menu:popover-open');
            await tab.click('#tc-column-menu button[value=' + action + ']');
        };
        // Every line of the table has the same cells in the same places.
        const agrees = async (keys, waiting) => {
            await tab.waitForFunction(keys => {
                const cells = [...document.querySelectorAll('thead tr:first-child th[data-width-key]')].slice(1);
                return cells.map(th => th.dataset.widthKey).join() === keys;
            }, {}, keys.join());
            const lines = await tab.evaluate(() => ({
                body:[...document.querySelectorAll('tbody tr')].map(tr => [...tr.cells].slice(1,-1).map(td => td.dataset.field).join()),
                widths:[...document.querySelectorAll('thead tr:not(.tc-space),tbody tr')].map(tr => tr.cells.length),
                labels:[...document.querySelectorAll('.tc-narrow input')].map(input => input.getAttribute('aria-label')),
                spans:[...document.querySelectorAll('.tc-space td')].map(td => td.colSpan),
            }));
            assert.deepEqual([...new Set(lines.body)],[keys.join()]);
            assert.deepEqual([...new Set([...lines.widths,...lines.spans])],[keys.length + 2]);
            assert.deepEqual(lines.labels,keys.map(key => COLUMNS.find(col => col.key === key)).filter(col => col.unit !== 'none' && col.key !== waiting).map(col => 'Filter ' + col.label));
            assert.equal((await query()).metrics,keys.join());
            assert.equal(await tab.evaluate(() => window.visitPath),undefined);
        };
        const row = id => tab.$eval('tbody tr:has(th[data-list-item="' + id + '"])', tr => Object.fromEntries(
            [...tr.cells].slice(1,-1).map(td => [td.dataset.field,td.textContent])));

        // The header menu and dragging change the table where it stands.
        assert.equal(boards.length,1);
        await menu('cost','fit');
        await tab.waitForFunction(() => document.querySelector('th[data-width-key=cost]').style.minWidth);
        assert.match((await query())['col-widths'],/^cost\.\d+$/);
        await agrees(BASE);
        await tab.evaluate(() => {
            const drag = new DragEvent('dragstart', {bubbles:true, dataTransfer:new DataTransfer()});
            document.querySelector('th[data-width-key="confidence"]').dispatchEvent(drag);
        });
        await tab.waitForFunction(() => {
            const target = document.querySelector('th[data-width-key="best"]');
            target.dispatchEvent(new DragEvent('dragover', {bubbles:true, dataTransfer:new DataTransfer()}));
            return target.classList.contains('tc-drop');
        });
        await tab.evaluate(() => document.querySelector('.tc-drop').dispatchEvent(new DragEvent('drop',{bubbles:true})));
        await agrees(['confidence','best','cost']);
        assert.equal(await tab.evaluate(() => document.activeElement.closest('th')?.dataset.widthKey),'confidence');
        await tab.type('.tc-narrow input[aria-label="Filter Buy"]','<5200');
        await tab.waitForFunction(() => document.querySelector('.tc-title h2').textContent === '200 of 400 matches');
        await menu('cost','hide');
        await agrees(['confidence','best']);
        assert.equal(await tab.evaluate(() => document.activeElement.closest('th')?.dataset.widthKey),'best');
        // A hidden column still filters, as it does on the server.
        assert.equal(await tab.$eval('.tc-title h2', h => h.textContent),'200 of 400 matches');
        assert.match((await query()).gf,/cost/);

        // The picker follows the table, and the table follows the picker.
        const tick = key => tab.click('#tc-columns input[value="' + key + '"]');
        await tab.click('.tc-pick');
        await tab.waitForSelector('#tc-columns[data-enhanced]');
        const ticked = () => tab.$$eval('#tc-columns input:checked', boxes => boxes.map(box => box.value));
        assert.deepEqual(await ticked(),['confidence','best']);
        await tick('cost');
        await agrees(['confidence','best','cost']);
        assert.equal(await tab.$eval('.tc-narrow input[aria-label="Filter Buy"]', input => input.value),'<5200');
        await tab.click('.tc-col:has([value=cost]) [data-move=up]');
        await agrees(['confidence','cost','best']);
        await tab.$eval('.tc-narrow button', button => button.click());
        await tab.waitForFunction(() => document.querySelector('.tc-title h2').textContent === '400 matches');
        await tab.click('#tc-size-toggle');
        assert.match(await tab.$eval('#tc-size-cost', field => field.value),/^\d+$/);
        await tab.$eval('#tc-size-cost', field => { field.value = 222; field.dispatchEvent(new Event('input',{bubbles:true})); });
        await tab.waitForFunction(() => document.querySelector('th[data-width-key=cost]').style.minWidth === '222px');
        assert.equal((await query())['col-widths'],'cost.222');
        await tab.click('#tc-size-reset');
        await tab.waitForFunction(() => !document.querySelector('th[data-width-key=cost]').style.minWidth);
        assert.equal((await query())['col-widths'],undefined);
        await tab.click('#tc-size-toggle');
        assert.equal(boards.length,1,'Columns the ranking holds need no request');

        // A column the ranking came without opens at once and fills in.
        await tab.$eval('th[data-width-key=best] a', link => link.click());
        await tab.waitForSelector('tbody tr:first-child th[data-list-item="1"]');
        await tab.$eval('#tc-table-page', el => el.scrollTop=44*150);
        await tab.waitForSelector('tbody tr th[data-list-item="150"]');
        await tab.$eval('tbody tr:has(th[data-list-item="150"])', tr => { tr.classList.add('tc-selected'); window.selected = tr; });
        let send;
        answer = respond => { send = respond; };
        await tick('sold');
        await agrees(['confidence','cost','best','sold'],'sold');
        assert.deepEqual(await row(150),{confidence:'High',cost:'5,150',best:'251',sold:'…'});
        assert.equal(await tab.$eval('#tc-trades', table => table.getAttribute('aria-busy')),'true');
        // Another choice does not wait for the first.
        await tick('confidence');
        await tab.waitForFunction(() => !document.querySelector('tbody td[data-field=confidence]'));
        await tick('profit_per_day');
        send();
        await tab.waitForFunction(() => document.querySelector('tbody td[data-field=sold]').textContent.endsWith('h'));
        assert.equal(await tab.$eval('tbody tr:has(th[data-list-item="150"]) .tc-caution', note => note.textContent),' · Limited history');
        assert.equal(await tab.$('tbody tr:has(th[data-list-item="151"]) .tc-caution'),null);
        while (boards.length < 3) await new Promise(done => setTimeout(done,10));
        // By now the server has ranked again, so this answer is a whole one.
        snapshot = 'b';
        send();
        await tab.waitForFunction(() => !document.querySelector('#tc-trades').hasAttribute('aria-busy'));
        assert.equal(await tab.$('tbody .tc-caution'),null);
        // Hidden columns stay with the ranking. The next request keeps them.
        assert.deepEqual(boards.slice(1),[['best','cost','confidence','sold'],['best','cost','confidence','sold','profit_per_day']]);
        // As in the form it replaces, the picker's order is the table's.
        const chosen = ['cost','best','profit_per_day','sold'];
        await agrees(chosen);
        assert.deepEqual(await row(150),{cost:'5,150',best:'251',sold:'6d 6h',profit_per_day:'1,500'});
        // The browser may follow a header that grew by a pixel.
        assert.ok(Math.abs(await tab.$eval('#tc-table-page', el => el.scrollTop) - 44*150) < 4);
        assert.ok(await tab.evaluate(() => window.selected.isConnected && window.selected.cells[0].dataset.listItem === '150'));
        assert.ok(await tab.evaluate(() => window.redrawn > 0));
        // Its heading ranks and its box filters like the others.
        await tab.keyboard.press('Escape');
        await tab.click('th[data-width-key=profit_per_day] a');
        await tab.waitForSelector('tbody tr:first-child th[data-list-item="400"]');
        await tab.type('.tc-narrow input[aria-label="Filter Last sold"]','2d');
        await tab.waitForFunction(() => document.querySelector('.tc-title h2').textContent === '48 of 400 matches');
        await tab.$eval('.tc-narrow button', button => button.click());
        await tab.click('th[data-width-key=best] a');
        await tab.waitForSelector('tbody tr:first-child th[data-list-item="1"]');

        // Charts load for the rows in view and need no other ranking.
        answer = respond => respond();
        await tab.click('.tc-pick');
        await tick('market-trend-7');
        await tab.waitForSelector('tbody svg.tc-spark');
        assert.equal(batches.length,1);
        await tick('market-floor-30');
        await tab.waitForFunction(() => [...document.querySelectorAll('tbody tr')].slice(0,5).every(tr => tr.querySelectorAll('svg').length === 2));
        await tick('market-trend-7');
        await agrees([...chosen,'market-floor-30']);
        assert.equal(boards.length,3);
        await tab.keyboard.press('Escape');

        await loaded();
        batches.length = 0;
        await tab.click('th[data-width-key="confidence"] a');
        await tab.focus('tbody tr');
        await tab.keyboard.press('ArrowRight');
        await tab.waitForSelector('tbody td[data-field=best]:focus');
        await tab.keyboard.press('ArrowDown');
        assert.equal(await tab.evaluate(() => document.activeElement.parentNode.rowIndex),
            await tab.$eval('tbody tr:nth-child(2)', tr => tr.rowIndex));
        await tab.click('#tc-live-flips');
        await tab.waitForSelector('.tc-live-quote');
        assert.ok(batches[0].quotes.length < 20);
        assert.deepEqual(await tab.evaluate(() => window.subscription.filter.Items),batches[0].quotes.map(route => route[0]));
        price = 7555;
        await tab.evaluate(() => window.socket.onmessage({data:'{"SubscriptionEvent":{"event":{}}}'}));
        await tab.waitForFunction(() => document.querySelector('.tc-live-quote')?.textContent.includes('7,555'));
        assert.equal(await tab.$eval('tbody tr th', th => th.dataset.listItem),'3');
        await tab.click('#tc-live-flips');
        await tab.waitForFunction(() => window.socket.readyState === 3);
        assert.equal(await tab.$('.tc-live-quote'),null);
        metrics = [...BASE,...CHARTS];
        await loaded();
        await tab.waitForSelector('tbody svg[data-daily]');
        assert.equal(await tab.$eval('tbody td[data-field=market-drift-7]',td => td.textContent),'-20.0%');
        await tab.focus('tbody tr');
        await tab.keyboard.press('ArrowRight');
        await tab.waitForSelector('tr:has(th[data-list-item="1"]) td[data-field=best]:focus');
        await tab.$eval('#tc-table-page', el => el.scrollTop=el.scrollHeight);
        await tab.waitForSelector('tr:has(th[data-list-item="400"]) svg');
        assert.ok(batches.filter(batch => batch.charts).length >= 2);
        assert.ok(batches.every(batch => (batch.charts || batch.quotes).length < 20));
        await tab.waitForSelector('#tc-table-page:focus');
        await tab.keyboard.press('ArrowRight');
        await tab.waitForSelector('tr:has(th[data-list-item="1"]) td[data-field=cost]:focus');

        // Force the server's secondary keys to disagree with the incoming
        // score order. The high and low confidence bands both have ties.
        metrics = BASE;
        extra = {tie:item.map(n => item.length - n)};
        await loaded();
        for (const first of ['399','398']) {
            await tab.click('th[data-width-key="confidence"] a');
            assert.equal(await tab.$eval('tbody tr th', th => th.dataset.listItem), first);
        }

        // A long touch may deliver a contextmenu and a compatibility click.
        // Neither may trigger the ordinary header sort after the menu opens.
        extra = {};
        await tab.setViewport({width:390,height:812,isMobile:true,hasTouch:true});
        await loaded();
        const before = tab.url();
        const buy = 'th[data-width-key="cost"] a';
        const {x,y} = await tab.$eval(buy, el => {
            el.scrollIntoView({block:'nearest',inline:'center'});
            const r = el.getBoundingClientRect();
            return {x:r.x + r.width / 2, y:r.y + r.height / 2};
        });
        const session = await tab.createCDPSession();
        try {
            await session.send('Input.dispatchTouchEvent',{type:'touchStart',touchPoints:[{x,y}]});
            await tab.waitForSelector('#tc-column-menu:popover-open[aria-label="Buy"]',{visible:true});
            await session.send('Input.dispatchTouchEvent',{type:'touchEnd',touchPoints:[]});
            await tab.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))));
            assert.equal(tab.url(),before);
            assert.equal(await tab.$eval('tbody th[data-list-item]',th=>th.dataset.listItem),'1');
        } finally {
            await session.detach();
        }
        await tab.setViewport({width:1400,height:800});

        // The menu can put a new column beside any heading.
        await loaded();
        await tab.click('th[data-width-key="cost"]',{button:'right'});
        await tab.waitForSelector('#tc-column-menu:popover-open');
        await tab.click('#tc-column-menu .tc-insert button[value=after]');
        await tab.type('#tc-insert-picker input','PROFIT');
        await tab.click('#tc-insert-picker button[value=profit_per_day]');
        await tab.waitForFunction(() => document.querySelector('tbody td[data-field=profit_per_day]')?.textContent === '10');
        await agrees(['best','cost','profit_per_day','confidence']);
        assert.equal(await tab.evaluate(() => document.activeElement.closest('th')?.dataset.widthKey),'profit_per_day');

        // Without the new column's data the server draws the same view.
        await loaded();
        answer = (_, fail) => fail();
        await tab.click('.tc-pick');
        await tab.waitForSelector('#tc-columns[data-enhanced]');
        await tick('sold');
        await tab.waitForFunction(() => window.visitPath?.includes('metrics=best%2Ccost%2Cconfidence%2Csold'));

        // Until the ranking arrives, header changes go through the address.
        let late;
        answer = respond => { late = respond; };
        await tab.goto('http://flip.test/');
        while (!late) await new Promise(done => setTimeout(done,10));
        await menu('cost','hide');
        await tab.waitForFunction(() => window.visitPath?.includes('metrics=best%2Cconfidence'));
        // The picker holds on to a choice until the table can show it.
        await tab.click('.tc-pick');
        await tab.waitForSelector('#tc-columns[data-enhanced]');
        await tick('confidence');
        assert.deepEqual(await heads(),BASE);
        await tab.evaluate(() => { delete window.visitPath; });
        late();
        await agrees(['best','cost']);
        assert.deepEqual(errors,[]);
        console.log('Passed lazy loading, ordering, local columns, touch hold, keyboard, live quotes and virtual history');
    } finally { await browser.close(); }
}
run().catch(e => {console.error(e);process.exitCode=1;});
