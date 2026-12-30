'use strict';
// The item price chart as a reader uses it: inspecting, zooming, trying a
// price, comparing worlds and craft cost. Needs the Topcoat fixture.
const assert = require('node:assert/strict');
const puppeteer = require('puppeteer');
const base = process.env.BASE_URL || 'http://127.0.0.1:8080', world = process.env.TEST_WORLD || 'Gilgamesh';
const path = '/item/' + world + '/' + (process.env.TEST_ITEM || 5057);

(async () => {
    const browser = await puppeteer.launch({headless:true, executablePath:process.env.CHROMIUM, args:['--no-sandbox']});
    const tab = await browser.newPage(), errors = [];
    tab.on('pageerror', e => errors.push(e.message));
    const text = selector => tab.$eval(selector, n => n.textContent);
    const attr = (selector, name) => tab.$eval(selector, (n, key) => n.getAttribute(key), name);
    const top = selector => tab.$eval(selector, n => n.getBoundingClientRect().top + scrollY);
    const aligned = async () => assert.ok(await tab.evaluate(() => {
        const plot = document.querySelector('.tc-live-plot .tc-plot').getBoundingClientRect();
        const tag = document.querySelector('.tc-ask-tag').getBoundingClientRect();
        const line = document.querySelector('.tc-asking').getBoundingClientRect();
        return tag.width > 0 && tag.left >= plot.left && tag.right <= plot.right &&
            Math.abs(tag.top + tag.height / 2 - line.top) < 1;
    }), 'The price handle should line up with the plotted asking price');
    const open = async (address, {phone = false, theme = 'dark'} = {}) => {
        await tab.setViewport({width:phone ? 390 : 1360, height:900, isMobile:phone, hasTouch:phone});
        await tab.setCookie(...Object.entries({TOPCOAT:'1', HOME_WORLD:world, HIDE_ADS:'true', theme_mode:theme}).map(([name, value]) => ({name, value, url:base})));
        await tab.goto(new URL(address, base).href);
        await tab.waitForSelector('#tc-chart-fold');
        await tab.$eval('#tc-chart-fold', n => { n.open = true; });
        await tab.waitForSelector('.tc-live-plot .tc-plot[role=slider]');
        await tab.waitForFunction(() => /sales/.test(document.querySelector('#tc-ask dl')?.textContent || ''));
        await aligned();
    };
    const audit = async name => {
        await tab.addScriptTag({path:require.resolve('axe-core/axe.min.js')});
        const found = await tab.evaluate(async () => (await window.axe.run({include:[['#tc-answer'], ['#tc-chart-fold']]},
            {runOnly:['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa']})).violations.map(v => v.id + ' ' + v.nodes.map(n => n.target).join(' ')));
        assert.deepEqual(found, [], name);
    };
    try {
        await open(path);
        // The answer comes with the page and gives its evidence.
        assert.match(await text('#tc-answer p'), /Fair (?:[NH]Q )?price|[Nn]ot enough|No recent/);
        assert.match(await text('#tc-answer .tc-confidence'), /confidence|Not enough sales/);
        await tab.click('#tc-answer summary');
        assert.ok(await tab.$$eval('#tc-answer li', rows => rows.length >= 1 && rows.every(r => r.textContent.length > 10)));

        // One line per quality, no dashes, and no per-sale bars.
        assert.ok(await tab.$$eval('.tc-plot *', nodes => nodes.every(n => getComputedStyle(n).strokeDasharray === 'none')));
        assert.equal(await tab.$$eval('.tc-plot .tc-volume', n => n.length), 1);
        assert.ok((await tab.$$('.tc-stock-bar')).length > 0, 'Listings share the price axis');

        // Keys read the same words as the list. Zooming moves nothing.
        await tab.$eval('.tc-plot', n => n.focus());
        await tab.keyboard.press('Home');
        assert.equal(await attr('.tc-plot', 'aria-valuenow'), '1');
        await tab.keyboard.press('ArrowRight');
        assert.equal(await attr('.tc-plot', 'aria-valuetext'), await text('.tc-chart-table li:nth-child(2)'));
        const settled = await top('.tc-plot');
        await tab.keyboard.press('End');
        await tab.keyboard.press('+');
        assert.equal(await tab.$eval('.tc-plot-reset', b => b.disabled), false);
        assert.equal(await top('.tc-plot'), settled);
        await tab.keyboard.press('Escape');
        assert.equal(await tab.$eval('.tc-plot-reset', b => b.disabled), true);

        // Drag across the plot to zoom, and hover for a tooltip.
        await tab.$eval('.tc-plot', n => n.scrollIntoView({block:'center'}));
        const plot = await (await tab.$('.tc-plot')).boundingBox();
        await tab.mouse.move(plot.x + 120, plot.y + 160);
        await tab.waitForFunction(() => !document.querySelector('.tc-plot-tip').hidden);
        await tab.mouse.down();
        await tab.mouse.move(plot.x + 480, plot.y + 160, {steps:5});
        await tab.waitForSelector('.tc-zooming[visibility=visible]');
        await tab.mouse.up();
        await tab.waitForFunction(() => !document.querySelector('.tc-plot-reset').disabled);
        await tab.click('.tc-plot-reset');

        // Drag the price tag: the field and all the outcomes follow.
        const before = Number(await tab.$eval('#tc-ask-price', n => n.value)), tag = await (await tab.$('.tc-ask-tag')).boundingBox();
        await tab.mouse.move(tag.x + tag.width / 2, tag.y + tag.height / 2);
        await tab.mouse.down();
        await tab.mouse.move(tag.x + tag.width / 2, plot.y + 60, {steps:6});
        await tab.mouse.up();
        const raised = Number(await tab.$eval('#tc-ask-price', n => n.value));
        assert.ok(raised > before, raised + ' > ' + before);
        assert.equal(await attr('.tc-ask-tag', 'aria-valuenow'), String(raised));
        await aligned();
        const rows = await tab.$$eval('#tc-ask dl > div', n => n.map(d => d.textContent));
        assert.match(rows[0], /Listed for less[\d,]+\+? units?/);
        assert.match(rows[1], /Sold at this price or more/);
        assert.match(rows[2], /Likely time to sell/);
        assert.match(rows[3], /after tax|You receive/i);
        assert.ok((await tab.$eval('.tc-ask-more a', a => a.href)).includes('price=' + raised));
        await tab.focus('.tc-ask-tag');
        await tab.keyboard.press('ArrowDown');
        assert.ok(Number(await tab.$eval('#tc-ask-price', n => n.value)) < raised);
        await tab.$eval('#tc-ask-price', n => { n.value = ''; });
        await tab.type('#tc-ask-price', '100');
        await tab.select('#tc-ask-cost', 'own');
        await tab.type('[aria-label="My own cost per unit"]', '40');
        assert.match(await text('#tc-ask dl > div:last-child'), /Profit after tax55/);

        // Another period arrives in place and keeps the price being tried.
        const stay = await tab.evaluate(() => { window.stayed = 1; return location.href; });
        await tab.click('.tc-tabs a[href*="period=30"]');
        await tab.waitForFunction(old => location.href !== old, {}, stay);
        await tab.waitForFunction(() => !document.querySelector('#tc-market-series[aria-busy]'));
        assert.equal(await tab.evaluate(() => window.stayed), 1);
        assert.equal(await tab.$eval('#tc-ask-price', n => n.value), '100');
        const classic = new URL(await tab.$eval('.tc-tools .tc-mode', a => a.href));
        assert.equal(classic.searchParams.get('range'), '1mo');
        assert.equal(classic.searchParams.has('period'), false);
        assert.equal(await tab.$eval('.tc-chart-more', a => new URL(a.href).searchParams.get('range')), '1mo');

        await tab.click('#tc-travel > summary');
        await tab.waitForSelector('.tc-world-grid li');
        const prices = await tab.$$eval('.tc-world-grid li:not([data-home]) strong', n => n.map(e => e.textContent));
        assert.ok(prices.length > 1);
        await tab.$eval('#tc-need', n => { n.value = ''; });
        await tab.type('#tc-need', '3');
        assert.match(await text('.tc-plan'), /Cheapest: [\d,]+ gil|Only|Nothing/);
        if (await tab.$('#tc-sources:not([hidden])')) {
            await tab.click('#tc-sources > summary');
            await tab.waitForSelector('#tc-sources .tc-verdict');
        }
        for (const theme of ['dark', 'light']) for (const phone of [false, true]) {
            await open(path + '?period=365', {phone, theme});
            await tab.$$eval('.tc-explore:not([hidden])', all => all.forEach(d => { d.open = true; }));
            await tab.waitForSelector('.tc-world-grid li');
            assert.ok(await tab.evaluate(() => document.documentElement.scrollWidth <= innerWidth), 'No sideways scrolling');
            await audit(theme + (phone ? ' phone' : ' desktop'));
        }
        assert.deepEqual(errors, []);
        console.log('price chart ok');
    } finally { await browser.close(); }
})().catch(e => { console.error(e); process.exit(1); });
