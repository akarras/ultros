'use strict';
const assert = require('node:assert/strict');
const {join} = require('node:path');

// The whole ranking in the page: sorting, narrowing and scrolling must agree
// with the server's own answer for the same address, without asking for it.
module.exports = async function board(browser, base, world, artifacts) {
    const context = await browser.createBrowserContext();
    const tab = await context.newPage();
    const errors = [], requests = [];
    tab.on('pageerror', error => errors.push(error.message));
    tab.on('request', request => requests.push(new URL(request.url()).pathname));
    tab.setDefaultTimeout(30000);
    await tab.setCookie(...Object.entries({TOPCOAT:'1', HOME_WORLD:world, theme_mode:'dark', theme_palette:'ishgard', HIDE_ADS:'true'})
        .map(([name, value]) => ({name, value, url:base.href})));
    const live = '#tc-results[data-live]';
    const open = async path => {
        await tab.goto(new URL(path, base).href, {waitUntil:'domcontentloaded', timeout:60000});
        await tab.waitForSelector(live);
    };
    const settle = () => tab.evaluate(() => new Promise(r => setTimeout(() => requestAnimationFrame(() => requestAnimationFrame(r)), 120)));
    const count = () => tab.$eval('#tc-trades', table => Number(table.getAttribute('aria-rowcount')) - 2);
    const visible = () => tab.$$eval('#tc-trades tbody tr', rows => rows.map(row => ({
        place:Number(row.getAttribute('aria-rowindex')) - 3, item:row.cells[0].dataset.listItem,
        cells:[...row.querySelectorAll('td[data-field]')].map(td => td.textContent.trim()),
    })));
    // The same address without scripts is the server's version of the view.
    const server = async () => {
        const html = await (await fetch(tab.url(), {headers:{cookie:'TOPCOAT=1'}})).text();
        return tab.evaluate(html => {
            const doc = new DOMParser().parseFromString(html, 'text/html');
            return {title:doc.querySelector('#tc-results h2').textContent,
                rows:[...doc.querySelectorAll('#tc-trades tbody tr')].map(row => ({
                    item:row.cells[0].dataset.listItem,
                    cells:[...row.querySelectorAll('td[data-field]')].map(td => td.textContent.trim()),
                }))};
        }, html);
    };
    const agrees = async label => {
        const expected = await server(), rows = await visible();
        assert.equal(await count(), Number(expected.title.split(' ')[0].replaceAll(',', '')), label + ' total');
        // Each tool breaks exact ties its own way. Values must rank alike, and
        // any row whose value stands alone must be the same row.
        const rank = new URL(tab.url()).searchParams.get('rank');
        const key = (await tab.$$eval('#tc-trades tbody tr:first-child td[data-field]', cells => cells.map(td => td.dataset.field))).indexOf(rank);
        const last = expected.rows.at(-1)?.cells[key];
        for (const row of rows) {
            const other = expected.rows[row.place];
            if (!other) continue;
            if (key >= 0) assert.equal(row.cells[key], other.cells[key], label + ' value ' + row.place);
            const tied = key >= 0 && (row.cells[key] === last || expected.rows.filter(r => r.cells[key] === row.cells[key]).length > 1);
            if (!tied) assert.deepEqual({item:row.item, cells:row.cells}, other, label + ' row ' + row.place);
        }
    };
    const heading = key => '#tc-trades th[data-width-key="' + key + '"] a';
    const box = label => '#tc-trades .tc-narrow input[aria-label="Filter ' + label + '"]';
    const type = async (label, text) => {
        await tab.click(box(label), {count:3});
        await tab.keyboard.press('Backspace');
        if (text) await tab.keyboard.type(text);
        await settle();
    };
    try {
        await tab.setViewport({width:1360, height:850});
        // A page-specific bootstrap script in the snapshot would make
        // Topcoat discard the prefetched analyzer and load it a second time.
        await tab.goto(base.href);
        await tab.waitForSelector('#tc-appearance:not([hidden])');
        const origin = await tab.evaluate(() => performance.timeOrigin);
        const analyzer = 'a[data-topcoat-link=intent][href^="/scrip-sources/"]';
        await tab.focus(analyzer);
        await tab.waitForFunction(() => performance.getEntriesByType('resource').some(r =>
            r.name.includes('/static/workspace-board.js')));
        assert.ok(!requests.includes('/market-beta/scrip-sources/board'), 'Wait for the visit before fetching rankings');
        await tab.$eval(analyzer, a => a.click());
        await tab.waitForSelector(live);
        assert.equal(await tab.evaluate(() => performance.timeOrigin), origin, 'Open the analyzer in place');
        assert.equal(requests.filter(path => path === '/market-beta/scrip-sources/board').length, 1,
            'Opening a prepared analyzer should download the ranking once');
        const shifts = '/vendor-sell/' + world + '?profit=-50000000&metrics=listing,profit,quality&rank=listing&dir=asc';
        await open(shifts);
        assert.equal(requests.filter(path => path === '/market-beta/vendor-sell/board').length, 1,
            'The controller should reuse the early ranking download');
        const total = await count();
        assert.ok(total > 80, 'Seed a market with several pages');
        await agrees('first view');
        const drawn = (await visible()).length;
        assert.ok(drawn < total, 'Only the visible part belongs in the document');
        const height = await tab.$eval('#tc-table-page', n => n.scrollHeight);

        // No page, shard or ranking request from here on.
        requests.length = 0;
        const quiet = label => assert.deepEqual(requests.filter(path => !path.startsWith('/static/') && !path.startsWith('/api/')), [], label);
        await tab.click(heading('profit'));
        await settle();
        assert.equal(new URL(tab.url()).searchParams.get('rank'), 'profit');
        quiet('sorting');
        await agrees('sorted by profit');
        await tab.click(heading('profit'));
        await settle();
        assert.equal(await tab.$eval('#tc-trades th[data-width-key=profit]', th => th.getAttribute('aria-sort')), 'ascending');
        await agrees('reversed');
        assert.equal(await tab.$eval('#tc-table-page', n => n.scrollHeight), height);

        await type('Quality', 'nq');
        await type('Listed', '500-20k');
        quiet('narrowing');
        assert.match(await tab.$eval('#tc-results h2', n => n.textContent), / of [\d,]+ matches$/);
        assert.deepEqual(JSON.parse(new URL(tab.url()).searchParams.get('gf')),
            {listing:{op:'range', value:'500,20000'}, quality:{op:'contains', value:'nq'}});
        await agrees('narrowed');
        assert.equal(await tab.$('#tc-filters[data-dirty]'), null, 'A local filter is not an unfinished form');
        const csv = await tab.$eval('.tc-export-all', a => a.href);
        const lines = (await (await fetch(csv, {headers:{cookie:'TOPCOAT=1'}})).text()).trimEnd().split('\r\n');
        assert.equal(lines.length, await count() + 1, 'The export follows the visible view');
        await type('Listed', 'abc');
        assert.equal(await tab.$eval(box('Listed'), n => n.getAttribute('aria-invalid')), 'true');
        await type('Listed', '500-20k');
        const narrowed = await count();

        // A reload starts from the address and its boxes stay editable.
        await open(tab.url());
        assert.equal(await count(), narrowed);
        assert.equal(await tab.$eval(box('Listed'), n => n.value), '500 to 20k');
        await type('Listed', '');
        await type('Quality', '');
        assert.equal(await count(), total);
        assert.equal(new URL(tab.url()).searchParams.has('gf'), false);

        // Columns belong to the same view. Only one the ranking came without
        // needs a request, and the server draws the same table from the address.
        const tick = key => tab.click('#tc-columns [name=metrics][value="' + key + '"]');
        const shown = keys => tab.waitForFunction(keys => !document.querySelector('#tc-trades[aria-busy]') &&
            [...document.querySelectorAll('#tc-trades thead tr:first-child th[data-width-key]')].slice(1).map(th => th.dataset.widthKey).join() === keys, {}, keys.join());
        const opened = await tab.evaluate(() => performance.timeOrigin);
        requests.length = 0;
        await tab.click('.tc-pick');
        await tab.waitForSelector('#tc-columns[data-enhanced]');
        assert.equal(await tab.$('#tc-columns button[type=submit]').then(b => b.isVisible()), false, 'Each choice applies at once');
        await tick('profit');
        await shown(['listing','quality']);
        await tab.click('.tc-col:has([value=quality]) [data-move=up]');
        await shown(['quality','listing']);
        await tick('profit');
        await shown(['profit','quality','listing']);
        quiet('hiding, moving and showing columns');
        await agrees('columns moved');
        await tab.$eval('#tc-table-page', n => { n.scrollTop = n.scrollHeight / 2; });
        await settle();
        const middle = await tab.$eval('#tc-table-page', n => n.scrollTop);
        await tick('roi');
        await shown(['profit','quality','listing','roi']);
        assert.deepEqual(requests.filter(path => !path.startsWith('/static/') && !path.startsWith('/api/')), ['/market-beta/vendor-sell/board'], 'One ranking for a new column');
        assert.ok(Math.abs(await tab.$eval('#tc-table-page', n => n.scrollTop) - middle) < 60, 'A new column must keep the scroll position');
        await tab.$eval('#tc-table-page', n => { n.scrollTop = 0; });
        await settle();
        await agrees('column added');
        await tab.keyboard.press('Escape');
        await tab.click(heading('roi'));
        await settle();
        await agrees('sorted by an added column');
        assert.equal(await tab.evaluate(() => performance.timeOrigin), opened);
        const layout = await (await fetch(await tab.$eval('.tc-export-all', a => a.href), {headers:{cookie:'TOPCOAT=1'}})).text();
        assert.equal(layout.split('\r\n')[0], 'Item,Context,Profit,Quality,Listed,Return,Details,Market URL', 'The export has the visible columns');
        await open(shifts);

        // Every row is one scroll away, and the inspector can walk past the edge.
        await tab.$eval('#tc-table-page', n => { n.scrollTop = n.scrollHeight; });
        await settle();
        const last = (await visible()).at(-1);
        assert.equal(last.place, total - 1);
        assert.ok(await tab.evaluate(() => {
            const wrap = document.querySelector('#tc-table-page'), head = wrap.querySelector('thead th');
            return Math.abs(head.getBoundingClientRect().top - wrap.getBoundingClientRect().top) < 3;
        }), 'Headings must stay in view');
        await tab.$eval('#tc-table-page', n => { n.scrollTop = 0; });
        await settle();
        await tab.focus('#tc-trades tbody tr');
        await tab.keyboard.press('Enter');
        for (let i = 0; i < drawn + 5; i++) await tab.keyboard.press('ArrowDown');
        await settle();
        assert.equal(await tab.$eval('#tc-trades tr.tc-selected', n => Number(n.getAttribute('aria-rowindex')) - 3), drawn + 5);
        assert.ok(await tab.$eval('#tc-trades tr.tc-selected', n => n === document.activeElement));
        await tab.keyboard.press('Escape');

        // Leaving and coming back keeps the place.
        const top = await tab.$eval('#tc-table-page', n => n.scrollTop);
        assert.ok(top > 0);
        const chosen = '#tc-trades tbody tr[aria-rowindex="' + (drawn + 8) + '"] th a';
        await tab.click(chosen);
        await tab.waitForSelector('#overview h1');
        await tab.goBack();
        await tab.waitForSelector(live);
        await settle();
        assert.ok(Math.abs(await tab.$eval('#tc-table-page', n => n.scrollTop) - top) < 60, 'Back must keep the scroll position');
        if (artifacts) await tab.screenshot({path:join(artifacts, 'board-desktop.png')});

        // From the top, so no row sits half under the headings.
        await tab.$eval('#tc-table-page', n => { n.scrollTop = 0; });
        await settle();
        await tab.addScriptTag({path:require.resolve('axe-core/axe.min.js')});
        const audit = () => tab.evaluate(async () => (await window.axe.run({include:[['#tc-results']]}, {
            runOnly:{type:'tag', values:['wcag2a','wcag2aa','wcag21a','wcag21aa','wcag22aa']}
        })).violations.map(v => [v.id, v.nodes[0].target, v.nodes[0].failureSummary]));
        assert.deepEqual(await audit(), []);

        // Cards on a phone.
        await tab.setViewport({width:390, height:844, isMobile:true, hasTouch:true});
        await open(shifts);
        assert.equal((await visible()).length, 40);
        await tab.click('.tc-board-more:not([hidden])');
        const cards = await visible();
        assert.equal(cards.length, 80);
        // Start without any measured row heights, then cross the breakpoint
        // in the same document. The table needs spacers and the cards do not.
        const mobile = tab.viewport();
        const origins = await tab.evaluate(() => performance.timeOrigin);
        await tab.setViewport({...mobile, width:1100});
        await tab.waitForFunction(() => {
            const grid = document.querySelector('#tc-table-page');
            return grid.scrollHeight > grid.clientHeight && grid.querySelector('tfoot .tc-space:not([hidden])');
        });
        assert.ok((await visible()).length < cards.length);
        await tab.setViewport(mobile);
        await tab.waitForFunction(() => document.querySelectorAll('#tc-trades tbody tr').length === 80);
        assert.equal(await tab.evaluate(() => performance.timeOrigin), origins);
        assert.deepEqual(await visible(), cards);
        assert.ok(await tab.$eval('#tc-trades', table => !table.querySelector('.tc-space:not([hidden])')));
        await tab.select('.tc-board-bar select', 'profit');
        await settle();
        assert.equal(new URL(tab.url()).searchParams.get('rank'), 'profit');
        await agrees('phone ranking');
        const word = await tab.$eval('#tc-trades tbody th a > span', n => n.firstChild.textContent.split(' ')[0]);
        await tab.type('#tc-filters [name=q]', word);
        await settle();
        assert.ok(await tab.$$eval('#tc-trades tbody th a > span', (names, word) => names.every(n => n.firstChild.textContent.toLowerCase().includes(word.toLowerCase())), word));
        assert.ok(await tab.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1));
        if (artifacts) await tab.screenshot({path:join(artifacts, 'board-phone.png')});

        // Without the ranking the page of rows and its pager still work.
        await tab.setViewport({width:1360, height:850});
        await tab.setRequestInterception(true);
        tab.on('request', request => new URL(request.url()).pathname.endsWith('/board') ? request.abort() : request.continue());
        await tab.goto(new URL(shifts, base).href, {waitUntil:'domcontentloaded'});
        await tab.waitForSelector('#tc-results:not([data-board]) .tc-grid-pager', {visible:true});
        assert.equal((await visible()).length, 40);

        const bare = await (await fetch(new URL('/flip-finder/' + world, base), {headers:{cookie:'TOPCOAT=1'}})).text();
        assert.match(bare, /data-limit="roi"/, 'A bare address opens the practical scan');
        const cold = await context.newPage();
        const boot = [];
        cold.on('request', request => boot.push(new URL(request.url()).pathname));
        await cold.goto(new URL('/flip-finder/' + world, base).href, {waitUntil:'load'});
        await cold.waitForSelector('#tc-results');
        assert.equal(await cold.$eval('#tc-analysis [name=rank]', el => el.value), 'best');
        await cold.evaluate(() => new Promise(resolve => requestIdleCallback(() => requestAnimationFrame(resolve))));
        assert.deepEqual(boot.filter(path => path.startsWith('/item/') ||
            /^\/static\/workspace-(item|market|plot|flip-grid|flip-rows|live)\.js$/.test(path)), [],
            'The first trades should not fetch item pages or optional features');
        await cold.close();
        assert.deepEqual(errors, []);
        console.log('Board sorting, filters, columns, reload, scrolling, Back, phone cards and fallback passed for', total, 'rows');
    } finally { await context.close(); }
};

if (require.main === module) {
    const puppeteer = require('puppeteer');
    (async () => {
        const browser = await puppeteer.launch({headless:true, executablePath:process.env.CHROMIUM || undefined, args:['--no-sandbox']});
        try {
            await module.exports(browser, new URL(process.env.BASE_URL || 'http://127.0.0.1:8080'), process.env.TEST_WORLD || 'Gilgamesh', process.env.ARTIFACTS);
        } finally { await browser.close(); }
    })().catch(error => { console.error(error); process.exit(1); });
}
