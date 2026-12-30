// Exercise the server-drawn tables of Item Explorer, a job's other gear and
// Currency Exchange in Chrome with the real Topcoat runtime. The markup is what topcoat/grid.rs
// prints. No database, external assets or running application required.
'use strict';
const assert = require('node:assert/strict');
const fs = require('node:fs');
const {join} = require('node:path');
const puppeteer = require('puppeteer');

const LABELS = {price:'NQ', hq:'HQ', vendor:'Vendor', world:'Best world', 'market-trend-7':'Sales trend'};
const START = ['price','hq','vendor'];
// Every page names its own signals. A later table has to name the page's.
const shown = id => id.padStart(32,'a'), address = id => id.padStart(32,'b');
const escaped = text => text.replaceAll('&','&amp;').replaceAll('"','&quot;').replaceAll('<','&lt;').replaceAll('>','&gt;');
const declare = (id, value) => '<!--::topcoat::signal(' + escaped(JSON.stringify({t:'signal',id,v:value})) + ')-->';
const read = id => '(cx.hydrate({"t":"Signal","id":"' + id + '"}))';
const set = id => escaped('(__local0) => ' + read(id) + '.set(__local0.data)');

function layout(params) {
    const parts = (params.get('col-widths') || '').split('.'), widths = {};
    for (let i = 1; i < parts.length; i += 2) widths[parts[i - 1]] = parts[i];
    return {metrics:(params.getAll('metrics').join() || START.join()).split(','), widths, page:params.get('page') || '1'};
}
const query = (params, changes) => {
    const next = new URLSearchParams(params);
    for (const [name, value] of Object.entries(changes)) next.set(name, value);
    return '?' + escaped(String(next));
};

function table(params, id, job) {
    const {metrics:asked, widths, page} = layout(params), metrics = asked.filter(key => !job || key !== 'world'), columns = ['item', ...metrics];
    const heads = columns.map((key, i) => {
        const chart = key.startsWith('market-trend'), label = LABELS[key] || 'Item';
        return '<th scope="col" role="columnheader" data-width-key="' + key + '" data-rank-label="' + label + '"' +
            (widths[key] ? ' style="min-width:' + widths[key] + 'px"' : '') + (key === 'price' ? ' aria-sort="descending"' : '') +
            (i ? ' draggable="true"' : '') + (chart ? ' tabindex="0"' : '') +
            (i ? ' data-topcoat-bind:hidden="' + escaped(read(shown(id)) + '.get().contains(cx.hydrate({"t":"str","v":",' + key + ',"})).not()') + '"' : '') + '>' +
            (chart ? '<span>' + label + '</span>' : '<a class="tc-rank" data-topcoat-link="intent" href="' + query(params, {sort:key}) + '">' + label + '</a>') + '</th>';
    }).join('');
    const css = columns.slice(1).map((_, i) =>
        '#tc-table-page:has(th:nth-child(' + (i + 2) + ')[hidden]) tr>:nth-child(' + (i + 2) + '){display:none!important}').join('');
    const rows = Array.from({length:40}, (_, i) => '<tr><th scope="row" data-list-item="' + (i + 1) + '"><div class="tc-list-choice"><a href="/item/Siren/' + (i + 1) + '"><span>Item ' + (i + 1) + '<small>Metal</small></span></a></div></th>' +
        metrics.map(key => '<td data-field="' + key + '">' + key + ' ' + (i + 1) + '</td>').join('') + '</tr>').join('');
    return '<div id="tc-table-page" class="tc-scroll" tabindex="0"><table class="tc-compact">' + declare(shown(id), ',' + metrics.join() + ',') +
        '<thead role="rowgroup"><tr role="row">' + heads + '</tr></thead><style>' + css + '</style><tbody>' + rows + '</tbody></table></div>' +
        '<nav class="tc-grid-pager"><a rel="next" href="' + query(params, {page:Number(page) + 1}) + '#tc-table-page">Next</a></nav>';
}

let opened = 0;
function document(url) {
    const id = String(++opened);
    const params = url.searchParams, asked = layout(params).metrics, packed = params.get('col-widths') || '';
    // One world has no best world to name, so a job keeps that choice unseen.
    const job = url.pathname.startsWith('/items/jobset/'), metrics = asked.filter(key => !job || key !== 'world');
    const fixed = key => job && ['price','world'].includes(key) ? ' disabled' : '';
    const picks = [...asked, ...Object.keys(LABELS).filter(key => !asked.includes(key))];
    const hidden = [...params].filter(([name]) => name !== 'q').map(([name, value]) => '<input type="hidden" name="' + name + '" value="' + escaped(value) + '">').join('');
    const drawn = '<div data-drawn="">' + table(params, id, job) + '</div>';
    return `<!doctype html><html lang="en"><head><title>Items</title><link rel="stylesheet" href="/workspace-grid.css">
    <style>#tc-columns{margin:auto 0 auto auto}#tc-columns:not(.tc-sizing) .tc-size-field{display:none}td,th{white-space:nowrap}body{min-height:3000px}</style>
    <template id="tc-runtime" data-browse="/items"></template></head><body><main id="main-content"><div id="tc-page">${job ? '<section id="tc-jobset"><a id="back" href="/items?world=Siren">Items</a><a id="toggle" href="' + query(params, {'show-non-market':'true'}) + '">All gear</a><section id="tc-jobset-other"><div id="tc-explorer">' : '<section id="tc-explorer">'}
    <div class="tc-title"><h1>Items</h1><button type="button" class="tc-pick" popovertarget="tc-columns">Columns</button></div>
    <form id="tc-filters" method="get" data-tc-browse="true">${hidden}<input name="q" value="${escaped(params.get('q') || '')}"><button>Show</button></form>
    <p class="tc-rule-chips"><a id="rule" href="${query(params, {'min-ilvl':''})}">Remove</a><a id="preset" href="?metrics=price&amp;world=Siren">Preset</a><a id="item" href="/item/Siren/1?quality=hq">Item</a></p>
    <div class="tc-column-panel"><form id="tc-columns" method="get"${job ? ' action="#tc-jobset-other"' : ''} data-tc-browse="true" popover="auto">
    <input type="hidden" name="world" value="Siren"><input type="hidden" name="col-widths" value="${packed}"${packed ? '' : ' disabled'}>
    <button type="button" id="tc-size-toggle" onclick="this.form.classList.toggle('tc-sizing')">Widths</button><input type="search" id="tc-col-find">
    <template id="tc-col-move"><button type="button" data-move="up">Up</button><button type="button" data-move="down">Down</button></template>
    <template id="tc-width-input"><input type="number" min="60" max="800" class="tc-size-field"></template>
    <button type="button" id="tc-size-reset">Reset all</button><button type="button" id="tc-adjust-widths" hidden>Resize on table</button>
    <div class="tc-col tc-size-first"><label for="tc-size-item">Item</label></div>
    <div class="tc-col-choices">${picks.map(key => '<div class="tc-col"><label><input type="checkbox" name="metrics" value="' + key + '"' + (asked.includes(key) ? ' checked' : '') + fixed(key) + '>' + LABELS[key] + '</label>' +
        (fixed(key) && asked.includes(key) ? '<input type="hidden" name="metrics" value="' + key + '">' : '') + '</div>').join('')}</div>
    <a id="defaults" href="?world=Siren&amp;metrics=price">Defaults</a><span role="status" id="tc-col-status"></span><button type="submit">Apply</button></form>
    <div id="tc-column-menu" popover="auto" role="group"><button type="button" value="fit">Fit</button><button type="button" value="left">Left</button><button type="button" value="right">Right</button><button type="button" value="hide">Hide</button></div></div>
    ${declare(shown(id), ',' + metrics.join() + ',')}${declare(address(id), '')}<div id="tc-grid" data-topcoat-on:shown="${set(shown(id))}" data-topcoat-on:address="${set(address(id))}">
    <!--::topcoat::shard::start("/market-beta/table", "ident", ["${escaped('cx.hydrate("' + id + '")')}", "${escaped(read(address(id)) + '.get()')}"])-->${drawn}<!--::topcoat::shard::end("ident")--></div>
    ${job ? '</div></section></section>' : '</section>'}</div></main><script type="module">
    import * as runtime from '/workspace-runtime.js';
    import {setupTables} from '/workspace-tables.js';
    const one = (s,root=document) => root.querySelector(s), all = (s,root=document) => [...root.querySelectorAll(s)];
    const el = (tag,text='',className='') => Object.assign(document.createElement(tag),{textContent:text,className});
    runtime.start(signal => {
        window.mounted = (window.mounted || 0) + 1;
        setupTables({one,all,el,signal,revision:'',read:()=>false,storageSet(){},state:async()=>runtime,dialogControl(){}});
    });
    </script></body></html>`;
}

async function run() {
    const browser = await puppeteer.launch({headless:true, executablePath:process.env.CHROMIUM || undefined, args:['--no-sandbox']});
    try {
        const tab = await browser.newPage(), errors = [], tables = [], pages = [];
        tab.setDefaultTimeout(10000);
        await tab.setViewport({width:1400, height:800});
        tab.on('pageerror', error => errors.push(error.message));
        let answer = respond => respond(), rows = table;
        const drawn = (address, id) => {
            const {searchParams, pathname} = new URL(address, 'http://items.test');
            return rows(searchParams, id, pathname.startsWith('/items/jobset/'));
        };
        await tab.setRequestInterception(true);
        tab.on('request', req => {
            const url = new URL(req.url()), {pathname} = url;
            if (/^\/workspace-[a-z-]+\.(js|css)$/.test(pathname)) return req.respond({
                contentType:pathname.endsWith('css') ? 'text/css' : 'text/javascript',
                body:fs.readFileSync(join(__dirname,'../ultros/static',pathname),'utf8'),
            });
            const frame = html => req.respond({contentType:'application/x-ndjson', body:JSON.stringify({t:'snapshot',html}) + '\n'}).catch(() => {});
            if (pathname === '/items' || pathname === '/items/jobset/SAM') {
                // Pointing at a heading already fetches the page it sorts.
                if (!url.searchParams.has('sort')) pages.push(url.search);
                return req.method() === 'POST' ? frame(document(url)) : req.respond({contentType:'text/html', body:document(url)});
            }
            if (pathname !== '/market-beta/table') return req.respond({status:204});
            const {args:[id, address]} = JSON.parse(req.postData());
            tables.push({id, address, identity:req.headers()['x-topcoat-identity']});
            // A request that a newer one replaced can no longer be answered.
            answer(() => frame('<div data-drawn="' + escaped(address) + '">' + drawn(address, id) + '</div>'),
                () => req.respond({status:503}));
        });
        const open = async (search = '?world=Siren&q=iron', path = '/items') => {
            await tab.goto('http://items.test' + path + search);
            await tab.waitForFunction(() => window.mounted);
            await tab.evaluate(() => { window.page = document.querySelector('#tc-page'); });
            tables.length = pages.length = 0;
        };
        const query = () => tab.evaluate(() => Object.fromEntries(new URLSearchParams(location.search)));
        const settled = () => tab.waitForFunction(() => !document.querySelector('#tc-grid').hasAttribute('aria-busy'));
        // What a reader sees: the headings and the cells below them.
        const seen = () => tab.evaluate(() => [...document.querySelectorAll('#tc-table-page tr')].slice(0,2).map(tr =>
            [...tr.cells].slice(1).filter(cell => cell.getClientRects().length).map(cell => cell.dataset.widthKey || cell.dataset.field).join()));
        const agrees = async keys => {
            await tab.waitForFunction(keys => new URLSearchParams(location.search).get('metrics') === keys, {}, keys.join());
            await settled();
            assert.deepEqual(await seen(),[keys.join(),keys.join()]);
            assert.deepEqual(pages,[],'The page stays');
        };
        const menu = async (key, action) => {
            await tab.click('th[data-width-key="' + key + '"]',{button:'right'});
            await tab.waitForSelector('#tc-column-menu:popover-open');
            await tab.click('#tc-column-menu button[value=' + action + ']');
        };
        const focused = () => tab.evaluate(() => document.activeElement.closest('th')?.dataset.widthKey);
        const tick = key => tab.click('#tc-columns input[value="' + key + '"]');

        await open();
        assert.deepEqual(await seen(),[START.join(),START.join()]);
        assert.equal(await tab.$('#tc-grid[aria-busy]'),null);

        // A hidden column leaves before the answer, cells and all. What the
        // reader typed and the place on the page stay.
        await tab.$eval('#tc-filters [name=q]', field => { field.value = 'steel'; });
        await tab.evaluate(() => window.scrollTo(0,40));
        let send;
        answer = respond => { send = respond; };
        await menu('hq','hide');
        await tab.waitForSelector('#tc-grid[aria-busy=true]');
        assert.deepEqual(await seen(),['price,vendor','price,vendor']);
        assert.equal(await focused(),'vendor','The heading that takes its place has the focus');
        while (!send) await new Promise(done => setTimeout(done,10));
        assert.equal(await tab.$$eval('#tc-table-page tbody tr:first-child td', cells => cells.length),3);
        send();
        await agrees(['price','vendor']);
        assert.equal(await tab.$$eval('#tc-table-page tbody tr:first-child td', cells => cells.length),2);
        assert.deepEqual(tables,[{id:'1', identity:'ident', address:'/items?world=Siren&q=iron&metrics=price%2Cvendor'}]);
        assert.equal(await tab.$eval('#tc-filters [name=q]', field => field.value),'steel');
        assert.equal(await tab.evaluate(() => scrollY),40);
        assert.ok(await tab.evaluate(() => window.page === document.querySelector('#tc-page')));

        // Links and forms around the table lead to the same columns. A set of
        // columns and an item keep their own address.
        const target = id => tab.$eval(id, link => Object.fromEntries(new URL(link.href).searchParams));
        assert.equal((await target('#rule')).metrics,'price,vendor');
        assert.equal((await target('.tc-grid-pager a')).metrics,'price,vendor');
        assert.equal((await target('#preset')).metrics,'price');
        assert.equal((await target('#defaults')).metrics,'price');
        assert.deepEqual(await target('#item'),{quality:'hq'});
        assert.deepEqual(await tab.$$eval('#tc-filters [name=metrics]', fields => fields.map(field => field.value)),['price,vendor']);

        // The picker follows the table, and the table follows the picker.
        answer = respond => respond();
        await tab.click('.tc-pick');
        await tab.waitForSelector('#tc-columns[data-enhanced][data-live]');
        assert.deepEqual(await tab.$$eval('#tc-columns input:checked', boxes => boxes.map(box => box.value)),['price','vendor']);
        assert.equal(tables.length,1,'Opening the picker changes nothing');
        await tick('world');
        await agrees(['price','vendor','world']);
        await tab.click('.tc-col:has([value=vendor]) [data-move=up]');
        await agrees(['vendor','price','world']);
        await tab.click('#tc-size-toggle');
        await tab.waitForSelector('#tc-size-world');
        await tab.$eval('#tc-size-world', field => { field.value = 222; field.dispatchEvent(new Event('input',{bubbles:true})); });
        await tab.waitForFunction(() => document.querySelector('th[data-width-key=world]').style.minWidth === '222px');
        await agrees(['vendor','price','world']);
        assert.equal(await tab.$eval('th[data-width-key=world]', th => th.style.minWidth),'222px');
        assert.equal((await query())['col-widths'],'world.222');
        await tab.click('#tc-size-reset');
        await tab.waitForFunction(() => !document.querySelector('th[data-width-key=world]').style.minWidth);
        await agrees(['vendor','price','world']);
        assert.equal((await query())['col-widths'],undefined);
        await tab.click('#tc-size-toggle');
        assert.ok(await tab.$('#tc-columns:popover-open'),'The picker stays open');

        // Only the last of several quick choices is drawn.
        const held = [];
        answer = respond => { held.push(respond); };
        await tick('vendor');
        await tab.waitForFunction(() => document.querySelector('#tc-grid').hasAttribute('aria-busy'));
        while (held.length < 1) await new Promise(done => setTimeout(done,10));
        await tick('market-trend-7');
        while (held.length < 2) await new Promise(done => setTimeout(done,10));
        held[1]();
        held[0]();
        await agrees(['price','world','market-trend-7']);
        answer = respond => respond();
        // Each choice has been made already. Enter only closes the picker.
        assert.equal(await tab.$eval('#tc-columns button[type=submit]', button => button.getClientRects().length),0);
        await tab.evaluate(() => document.querySelector('#tc-columns').requestSubmit());
        await tab.waitForFunction(() => !document.querySelector('#tc-columns').matches(':popover-open'));
        assert.deepEqual(pages,[]);

        // Dragging, and the keyboard's way to the same menu.
        const count = tables.length;
        await tab.evaluate(() => document.querySelector('th[data-width-key="market-trend-7"]').dispatchEvent(
            new DragEvent('dragstart',{bubbles:true,dataTransfer:new DataTransfer()})));
        await tab.waitForFunction(() => {
            const over = document.querySelector('th[data-width-key=price]');
            over.dispatchEvent(new DragEvent('dragover',{bubbles:true,dataTransfer:new DataTransfer()}));
            return over.classList.contains('tc-drop');
        });
        await tab.evaluate(() => document.querySelector('.tc-drop').dispatchEvent(new DragEvent('drop',{bubbles:true})));
        await agrees(['market-trend-7','price','world']);
        assert.equal(await tab.$('.tc-drop'),null);
        assert.equal(await focused(),'market-trend-7');
        await tab.keyboard.down('Shift');
        await tab.keyboard.press('F10');
        await tab.keyboard.up('Shift');
        await tab.waitForSelector('#tc-column-menu:popover-open');
        assert.ok(await tab.$eval('#tc-column-menu [value=left]', button => button.disabled));
        await tab.click('#tc-column-menu [value=right]');
        await agrees(['price','market-trend-7','world']);
        await menu('world','fit');
        await tab.waitForFunction(() => document.querySelector('th[data-width-key=world]').style.minWidth);
        await agrees(['price','market-trend-7','world']);
        assert.match((await query())['col-widths'],/^world\.\d+$/);
        assert.equal(tables.length,count + 3);
        assert.ok(await tab.evaluate(() => window.page === document.querySelector('#tc-page')));

        // A divider sizes its column. It must not pick up the heading instead.
        await tab.click('.tc-pick');
        await tab.click('#tc-size-toggle');
        await tab.click('#tc-adjust-widths');
        const grip = await tab.waitForSelector('th[data-width-key=price] .tc-size-grip');
        await tab.evaluate(() => {
            window.drags = 0;
            document.addEventListener('dragstart', event => { if (!event.defaultPrevented) window.drags++; });
        });
        const {x, y, width, height} = await grip.boundingBox();
        await tab.mouse.move(x + width/2,y + height/2);
        await tab.mouse.down();
        await tab.mouse.move(x + width/2 + 60,y + height/2,{steps:8});
        await tab.mouse.up();
        assert.equal(await tab.evaluate(() => window.drags),0);
        const sized = await tab.$eval('th[data-width-key=price]', th => th.style.minWidth);
        assert.match(sized,/^\d+px$/);
        await tab.click('.tc-size-bar .tc-button');
        await tab.waitForFunction(() => /(^|\.)price\./.test(new URLSearchParams(location.search).get('col-widths')));
        await agrees(['price','market-trend-7','world']);
        assert.equal(await tab.$('.tc-size-bar'),null);
        assert.equal(await tab.$eval('th[data-width-key=price]', th => th.style.minWidth),sized);

        // Enter still points out a width that is out of range.
        await tab.click('.tc-pick');
        await tab.$eval('#tc-size-price', field => { field.value = 20; field.dispatchEvent(new Event('input')); });
        await tab.click('#tc-size-toggle');
        await tab.type('#tc-col-find','nothing');
        await tab.keyboard.press('Enter');
        assert.equal(await tab.evaluate(() => document.activeElement.id),'tc-size-price');
        await tab.$eval('#tc-size-price', field => { field.value = ''; field.dispatchEvent(new Event('input',{bubbles:true})); });
        await tab.keyboard.press('Escape');
        await tab.waitForFunction(() => !document.querySelector('th[data-width-key=price]').style.minWidth);
        await agrees(['price','market-trend-7','world']);

        // The next page and Back both open with the columns on show.
        await tab.$eval('.tc-grid-pager a', link => link.click());
        await tab.waitForFunction(() => new URLSearchParams(location.search).get('page') === '2');
        await tab.waitForFunction(() => document.querySelector('.tc-grid-pager a').search.includes('page=3'));
        assert.deepEqual(await seen(),Array(2).fill('price,market-trend-7,world'));
        await tab.goBack();
        await tab.waitForFunction(() => document.querySelector('.tc-grid-pager a').search.includes('page=2'));
        assert.deepEqual(await seen(),Array(2).fill('price,market-trend-7,world'));

        // An older address names columns another way. One list replaces it.
        await open('?world=Siren&hide-cols=world&col-order=hq');
        await menu('hq','hide');
        await agrees(['price','vendor']);
        assert.deepEqual(await query(),{world:'Siren',metrics:'price,vendor'});

        // A table drawn again keeps its cell navigation, and its first cell
        // stays in the tab order.
        assert.equal(await tab.$eval('#tc-table-page tbody th', th => th.tabIndex),0);
        await tab.focus('#tc-table-page tbody th');
        await tab.keyboard.press('ArrowRight');
        await tab.waitForSelector('tbody tr:first-child td[data-field=price]:focus');
        await tab.keyboard.press('ArrowDown');
        await tab.waitForSelector('tbody tr:nth-child(2) td[data-field=price]:focus');

        // A job's other gear is the same table inside another page. A choice
        // without a heading keeps its place and its width.
        await open('?world=Siren&metrics=world,price,vendor&col-widths=world.170','/items/jobset/SAM');
        await tab.click('.tc-pick');
        await tab.waitForSelector('#tc-columns[data-enhanced][data-live]');
        await tab.keyboard.press('Escape');
        assert.equal(tables.length,0,'Opening the picker changes nothing');
        await tab.click('th[data-width-key=price]',{button:'right'});
        await tab.waitForSelector('#tc-column-menu:popover-open');
        assert.ok(await tab.$eval('#tc-column-menu [value=hide]', button => button.disabled));
        await tab.click('#tc-column-menu .tc-insert [value=after]');
        await tab.click('#tc-insert-picker button[value=hq]');
        await tab.waitForFunction(() => new URLSearchParams(location.search).get('metrics') === 'world,price,hq,vendor');
        await settled();
        assert.deepEqual(await seen(),Array(2).fill('price,hq,vendor'));
        assert.equal((await query())['col-widths'],'world.170');
        assert.deepEqual(pages,[]);
        assert.equal(tables.length,1);
        assert.match(tables[0].address,/^\/items\/jobset\/SAM\?/);
        assert.deepEqual(await tab.$$eval('#tc-columns input:checked', boxes => boxes.map(box => box.value)),['world','price','hq','vendor']);
        assert.equal((await target('#toggle')).metrics,'world,price,hq,vendor');
        assert.deepEqual(await target('#back'),{world:'Siren'});
        await open('?world=Siren','/items/jobset/SAM');
        await menu('hq','hide');
        await agrees(['price','vendor']);
        assert.deepEqual(await target('#back'),{world:'Siren'},'Item Explorer keeps its own columns');
        await open('?world=Siren&hide-cols=world&col-order=hq');
        await menu('hq','hide');
        await agrees(['price','vendor']);

        // Without an answer to use, the address opens as a page.
        rows = () => '';
        await menu('vendor','hide');
        while (!pages.length) await new Promise(done => setTimeout(done,10));
        await tab.waitForFunction(() => document.querySelectorAll('#tc-table-page thead th').length === 2);
        assert.equal(new URLSearchParams(pages[0]).get('metrics'),'price');
        assert.deepEqual(errors,[]);

        // A request that fails does the same once the wait is over.
        rows = table;
        await open();
        answer = (_, fail) => fail();
        await menu('hq','hide');
        while (!pages.length) await new Promise(done => setTimeout(done,50));
        await tab.waitForFunction(() => document.querySelectorAll('#tc-table-page thead th').length === 3);
        assert.deepEqual(await seen(),['price,vendor','price,vendor']);
        assert.ok(errors.every(message => /503/.test(message)),errors.join());
        console.log('Passed hiding, drawing, picker, menu, insertion, dragging, widths, links, keyboard, job gear, Back and fallbacks');
    } finally { await browser.close(); }
}
run().catch(error => { console.error(error); process.exitCode = 1; });
