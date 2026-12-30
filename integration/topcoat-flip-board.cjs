// Exercise the real table adapters in Chrome with a deterministic ranking.
// No database, external assets or running application required.
'use strict';
const assert = require('node:assert/strict');
const fs = require('node:fs');
const {join} = require('node:path');
const puppeteer = require('puppeteer');

const item = Array.from({length:400}, (_,i) => i + 1);
const coded = (...d) => ({d, i:d.length === 1 ? undefined : item.map(n => (n-1) % d.length)});
function ranking(charts) {
    const cols = [
        {key:'best', label:'Score', unit:'number', format:'whole', n:item.map(n => 401-n)},
        {key:'cost', label:'Buy', unit:'number', format:'whole', n:item.map(n => n+5000)},
        {key:'confidence', label:'Confidence', unit:'text', text:coded('Medium','Low','High'), n:item.map(n => [3,2,1][n%3])},
    ];
    if (charts) for (const key of ['market-trend-7','market-drift-7','market-floor-30']) {
        cols.push({key, label:key, unit:'none', text:coded('')});
    }
    return {
        rank:'best', asc:false, item, name:coded(...item.map(n => 'Item ' + n)),
        href:coded('/item/Gilgamesh/{}'), action:coded('/item/Gilgamesh/{}?compare-buy-from=Siren&quality=nq'),
        note:item.map(String), warning:coded(''), quality:coded('nq'), meta:coded('NQ · Siren'),
        verb:coded('Verify trade'), cols:cols.map(col => ({...col, class:coded('')})),
    };
}

function page(pack) {
    const view = 'world=Gilgamesh&scan=all&rank=best&metrics=' + pack.cols.map(c => c.key).join(',');
    return `<!doctype html><html lang="en"><meta name="viewport" content="width=device-width"><style>
    #tc-table-page{height:320px;overflow:auto}tbody tr{height:44px}td,th{white-space:nowrap}
    .tc-sizer{visibility:collapse}.tc-space td{padding:0}.tc-spark{width:100px;height:25px}
    </style><div id="tc-page"><section id="tc-results" data-tool="flip-finder" data-page="1" data-board="/board?${view}">
    <div class="tc-title"><h2>400 matches</h2>
    <button id="tc-live-flips" hidden data-world="Gilgamesh">Live prices</button><a class="tc-export-all" href="/export.csv?${view}"></a></div>
    <div id="tc-flip-status" hidden><span></span></div>
    <div id="tc-flip-menu" popover><button value="fit">Fit</button><button value="right">Right</button></div>
    <div id="tc-table-page" tabindex="0"><table id="tc-trades"><thead><tr>
    <th data-width-key="item"><a href="?rank=item">Item</a></th>
    ${pack.cols.map(c => '<th data-width-key="'+c.key+'" data-rank-label="'+c.label+'">'+(c.unit === 'none' ? c.label : '<a href="?rank='+c.key+'">'+c.label+'</a>')+'</th>').join('')}
    <th>Details</th></tr></thead><tbody>
    <tr><th><a><img><span>Example</span></a></th>${pack.cols.map(c => '<td data-field="'+c.key+'"></td>').join('')}<td><div class="tc-result-actions"><a>Verify</a></div></td></tr>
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
    setupTables({one,all,el,signal,revision:''},()=>({lifetime:signal,source:{
        prepare(row){row.tabIndex=0},changed(){},adopt(board){Object.assign(this,board)}
    }}));
    </script></html>`;
}

async function run() {
    const browser = await puppeteer.launch({headless:true,executablePath:process.env.CHROMIUM || undefined, args:['--no-sandbox']});
    try {
        const tab = await browser.newPage(), errors = [], requests = [], batches = [];
        tab.setDefaultTimeout(10000);
        await tab.setViewport({width:1400,height:800});
        tab.on('pageerror', err => errors.push(err.message));
        await tab.setRequestInterception(true);
        let pack = ranking(false), price = 6000;
        tab.on('request', req => {
            const {pathname} = new URL(req.url());
            requests.push(pathname);
            const json = data => req.respond({contentType:'application/json',body:JSON.stringify(data)});
            if (pathname === '/') return req.respond({contentType:'text/html',body:page(pack)});
            if (pathname === '/board') return json(pack);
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
        await tab.click('th[data-width-key="cost"] a',{button:'right'});
        await tab.waitForSelector('#tc-flip-menu:popover-open');
        await tab.click('#tc-flip-menu button[value=fit]');
        await tab.waitForFunction(() => !!window.visitPath);
        assert.match(await tab.evaluate(() => window.visitPath),/col-widths=cost\.\d+/);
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
        await tab.waitForFunction(() => window.visitPath.includes('metrics=confidence%2Cbest%2Ccost'));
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
        pack = ranking(true);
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
        pack = ranking(false);
        pack.tie = item.map(n => item.length - n);
        await loaded();
        for (const first of ['399','398']) {
            await tab.click('th[data-width-key="confidence"] a');
            assert.equal(await tab.$eval('tbody tr th', th => th.dataset.listItem), first);
        }

        // A long touch may deliver a contextmenu and a compatibility click.
        // Neither may trigger the ordinary header sort after the menu opens.
        pack = ranking(false);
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
            await tab.waitForSelector('#tc-flip-menu:popover-open[aria-label="Buy"]',{visible:true});
            await session.send('Input.dispatchTouchEvent',{type:'touchEnd',touchPoints:[]});
            await tab.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))));
            assert.equal(tab.url(),before);
            assert.equal(await tab.$eval('tbody th[data-list-item]',th=>th.dataset.listItem),'1');
        } finally {
            await session.detach();
        }
        assert.deepEqual(errors,[]);
        console.log('Passed lazy loading, ordering, column controls, touch hold, keyboard, live quotes and virtual history');
    } finally { await browser.close(); }
}
run().catch(e => {console.error(e);process.exitCode=1;});
