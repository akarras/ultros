// Optional, local browser check. Exercise the real palette control on each
// primary layout. Disable motion so the contrast check sees settled colors.
'use strict';

const assert = require('node:assert/strict');
const puppeteer = require('puppeteer');
const {showTable, showFilters} = require('./topcoat-phone-controls.cjs');

const base = new URL(process.env.BASE_URL || 'http://127.0.0.1:8080');
assert.ok(['127.0.0.1', 'localhost', '[::1]'].includes(base.hostname), 'Local server required');
const picker = '/item/Aether/5057#market-picker';
const routes = ['/settings#labs', '/item/Gilgamesh/5057', picker, '/scrip-sources/Gilgamesh', '/items', '/list'];

// Populated deployments can also exercise the chart's private controls,
// a local stock count, date filters and column controls in each layout.
const pricing = process.env.TEST_PRICING === '1';
const study = '/item/Gilgamesh/5057?view=overlay&quality=nq&against=Faerie&range=7d&goal=950';
const basket = '/item/Gilgamesh/5057?view=basket&quality=nq&need=20';
const editor = '/recipe-analyzer/Gilgamesh?job=BSM&partial=1&metrics=profit,cost,price';
const resize = '/recipe-analyzer/Gilgamesh?job=BSM&metrics=profit,travel,last_sale';
if (pricing) routes.push(study, basket, editor, resize);

async function checkTheme(page, mode, palette) {
    await page.select('#tc-theme-palette', palette);
    return page.evaluate(async (mode, palette) => {
        const root = document.documentElement;
        for (const [key, value] of [['mode', mode], ['palette', palette]]) {
            const applied = key === 'mode' ? root.dataset.theme : root.dataset.palette;
            const cookie = 'theme_' + key + '=' + encodeURIComponent(value);
            if (applied !== value || localStorage.getItem('theme.' + key) !== value ||
                !document.cookie.split(/;\s*/).includes(cookie)) {
                throw new Error('Theme mismatch for ' + key + ' ' + value);
            }
        }
        await new Promise(done => requestAnimationFrame(() => requestAnimationFrame(done)));
        const result = await axe.run(document, {runOnly: {type: 'rule', values: ['color-contrast']}});
        return result.violations.flatMap(v => v.nodes.slice(0, 3).map(node => ({
            target: node.target, reason: node.failureSummary
        })));
    }, mode, palette);
}

async function run() {
    const browser = await puppeteer.launch({headless: true, args: [
        '--disable-background-networking', '--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE localhost, EXCLUDE 127.0.0.1'
    ]});
    try {
        const page = await browser.newPage();
        const failures = [];
        let count = 0;
        page.on('pageerror', error => failures.push(error.message));
        await page.setRequestInterception(true);
        page.on('request', request => {
            const target = new URL(request.url());
            if (target.origin === base.origin || ['data:', 'blob:'].includes(target.protocol)) return request.continue();
            return request.respond({status: 200, headers: {'access-control-allow-origin': '*'}, body: ''});
        });
        await page.setExtraHTTPHeaders({'Accept-Language': 'en-US'});
        await page.setCookie(...Object.entries({
            TOPCOAT: '1', HOME_WORLD: 'Gilgamesh', PRICE_ZONE: 'Gilgamesh',
            HIDE_ADS: 'true', theme_mode: 'dark', theme_palette: 'ultros'
        }).map(([name, value]) => ({name, value, url: base.href})));
        await page.emulateMediaFeatures([{name: 'prefers-reduced-motion', value: 'reduce'}]);
        for (const width of [390, 1360]) {
            await page.setViewport({width, height: 875, isMobile: width < 600, hasTouch: width < 600});
            for (const route of routes) {
                if (route === basket) {
                    await page.evaluate(() => localStorage.setItem('ultros.craft.on_hand.v1', '{"5057":12}'));
                }
                const response = await page.goto(new URL(route, base).href, {waitUntil: 'domcontentloaded'});
                assert.equal(response.status(), 200, route);
                assert.equal(response.headers()['x-ultros-renderer'], 'server', route);
                await page.waitForSelector('#tc-appearance:not([hidden])');
                if (route === picker) {
                    await page.waitForSelector('.tc-market-bar .tc-place', {visible:true});
                    await page.click('.tc-market-bar .tc-place');
                    await page.waitForSelector('#tc-place-dialog[open] .wp-scope[aria-current]', {visible:true});
                } else if (route === study) {
                    await page.waitForSelector('.tc-read-steps', {visible:true});
                    await page.$eval('.tc-study-plan', panel => { panel.open = true; });
                } else if (route === basket) {
                    await page.waitForSelector('#tc-basket-stock', {visible:true});
                    await page.evaluate(() => localStorage.removeItem('ultros.craft.on_hand.v1'));
                } else if (route === editor || route === resize) {
                    if (route === resize) {
                        if (width <= 720) await showFilters(page);
                        await page.click('#tc-column-filters summary');
                        await page.waitForFunction(()=>document.querySelector('#tc-add-rule option[value=dates]')?.textContent==='Date range (local)');
                        await page.select('#tc-add-rule [name=field]', 'last_sale');
                        await page.select('#tc-add-rule [name=op]', 'dates');
                        await showTable(page);
                        if (!await page.$eval('#tc-dense', n=>n.checked)) await page.click('#tc-dense');
                    }
                    await showTable(page);
                    await page.click('#tc-results [popovertarget="tc-columns"]');
                    await page.waitForSelector('#tc-size-toggle', {visible:true});
                    await page.click('#tc-size-toggle');
                    await page.waitForSelector('#tc-size-profit', {visible:true});
                    if (route === resize) {
                        await page.click('#tc-adjust-widths');
                        await page.waitForSelector('.tc-size-bar', {visible:true});
                        // A link inside a tinted row can pick up a second hover
                        // background. Exercise the actual caption in every palette.
                        if (width >= 1024) await page.hover('#tc-trades tbody th a small');
                    }
                }
                await page.evaluate(() => document.fonts.ready);
                await page.addScriptTag({path: require.resolve('axe-core/axe.min.js')});
                const palettes = await page.$$eval('#tc-theme-palette option', nodes => nodes.map(n => n.value));
                assert.ok(palettes.includes('ultros') && palettes.includes('ishgard'));
                for (const mode of ['dark', 'light']) {
                    await page.select('#tc-theme-mode', mode);
                    for (const palette of palettes) {
                        const issues = await checkTheme(page, mode, palette);
                        if (route === picker) {
                            assert.ok(await page.$('#tc-place-dialog[open] .wp-scope[aria-current]'));
                        }
                        if (route === editor) {
                            assert.ok(await page.$('#tc-columns:popover-open.tc-sizing'));
                        }
                        if (route === resize) {
                            assert.ok(await page.$('#tc-add-rule input[type=datetime-local]'));
                            assert.ok(await page.$('th[data-width-key=profit] [role=slider]'));
                            if (width >= 1024) assert.ok(await page.$('#tc-trades tbody th a:hover small'));
                        }
                        if (issues.length) failures.push({width, route, mode, palette, issues});
                        count++;
                    }
                }
            }
        }
        assert.deepEqual(failures, []);
        console.log('Palette persistence and text contrast passed for', count, 'combinations');
    } finally {
        await browser.close();
    }
}

run().catch(error => {
    console.error(error);
    process.exitCode = 1;
});
