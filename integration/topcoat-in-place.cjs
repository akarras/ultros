'use strict';
// Account pages open without a full reload. Walks between private and public
// pages as the demo account, then checks that each looks the same as when it is
// loaded, that its scripts run once, and that nothing is left behind.
// Needs the same server as topcoat-demo.cjs:
//
//   BASE_URL=http://127.0.0.1:8080 npm --prefix integration run test:topcoat-in-place
const assert = require('node:assert/strict');
const puppeteer = require('puppeteer');
const {env} = process;
const base = env.BASE_URL || 'http://127.0.0.1:8080', world = env.TEST_WORLD || 'Gilgamesh';

(async () => {
    const browser = await puppeteer.launch({headless:true, executablePath:env.CHROMIUM, timeout:180000, protocolTimeout:300000, args:['--no-sandbox']});
    const problems = [];
    try {
        const tab = await browser.newPage();
        const posts = [];
        await tab.setRequestInterception(true);
        tab.on('request', request => {
            if (request.headers()['x-topcoat-runtime'] === 'true') posts.push(new URL(request.url()).pathname);
            return new URL(request.url()).origin === new URL(base).origin ? request.continue() : request.abort();
        });
        tab.on('pageerror', error => problems.push(tab.url() + ': ' + error.message));
        await tab.setViewport({width:1440, height:900});
        await tab.setCookie(...Object.entries({TOPCOAT:'1', HOME_WORLD:world, HIDE_ADS:'true', LABS_DALAMUD:'true'})
            .map(([name, value]) => ({name, value, url:base})));
        await tab.goto(base + '/test/demo?redirect=/list&world=' + world + (env.KEEP ? '&keep=1' : ''), {timeout:180000});
        const ready = () => tab.waitForSelector('#tc-appearance:not([hidden])');
        await ready();
        const list = await tab.$$eval('a[href^="/list/"]', links => links.find(a => a.textContent.includes('Raid food'))?.getAttribute('href'));
        assert.ok(list, 'The demo list is missing');

        // One object on the window lives exactly as long as the document.
        await tab.evaluate(() => { window.kept = true; });
        // Scripts, live feeds and saved lists fill in after the page is shown.
        const settled = async () => {
            for (let last, same = 0, tries = 0; same < 4 && tries < 40; tries += 1) {
                await new Promise(done => setTimeout(done, 250));
                const text = await tab.evaluate(() => document.querySelector('#tc-page').innerText.length);
                same = text === last ? same + 1 : 0;
                last = text;
            }
        };
        const shown = () => tab.evaluate(() => ({
            title:document.title,
            // Times are relative and prices are live, so compare what is there.
            text:document.querySelector('#tc-page').innerText.replace(/Live · [\d:]+ [AP]M|Connecting…/g, 'Live').replace(/\d+/g, '#').replace(/\s+/g, ' ').trim(),
            sheets:[...document.styleSheets].filter(sheet => sheet.href?.includes('/workspace-') && sheet.media.mediaText !== 'not all')
                .map(sheet => sheet.href).sort(),
            dialogs:document.querySelectorAll('dialog').length,
        }));
        const press = async selector => {
            const href = await tab.$eval(selector, a => a.href);
            await tab.click(selector);
            await tab.waitForFunction(href => location.href === href, {timeout:30000}, href);
            await settled();
            assert.equal(await tab.evaluate(() => window.kept), true, selector + ' reloaded the page');
        };
        const link = path => '.side-nav a[href="' + path + '"]';
        const seen = {};
        const walk = async (name, selector) => {
            const before = posts.length;
            await press(selector);
            seen[name] = [tab.url(), await shown()];
            const own = new URL(tab.url()).pathname;
            assert.equal(posts.slice(before).filter(path => path === own).length, 1, name + ' was requested more than once');
        };
        // The list becomes the active one, which the directory then points out.
        await press('#tc-page a[href="' + list + '"]');
        await walk('groups', link('/groups'));
        await walk('retainers', link('/retainers/listings'));
        await walk('alerts', link('/alerts'));
        await walk('settings', link('/settings'));
        await walk('profile', link('/profile'));
        await walk('gil', link('/profile/gil'));
        await walk('changelog', link('/changelog'));
        await walk('lists', link('/list'));
        await walk('list', '#tc-page a[href="' + list + '"]');
        await walk('recipes', '.side-nav a[href^="/recipe-analyzer"]');

        // Back and forward cross the same boundary.
        assert.equal(await tab.goBack(), null);
        await tab.waitForSelector('#tc-shopping');
        await settled();
        assert.equal(await tab.evaluate(() => window.kept), true, 'Back reloaded the page');

        // A second set of listeners would open and close, or save twice.
        await tab.click('.tc-menu:has(.tc-edit-row) > summary');
        await tab.click('.tc-menu[open] .tc-edit-row');
        await tab.waitForSelector('#tc-adjust[open]', {visible:true});
        await tab.keyboard.press('Escape');
        await tab.waitForSelector('#tc-adjust', {hidden:true});

        // Links to the same list keep the rows and their controls working.
        await press('#tc-page a[href*="mode=activity"]');
        assert.equal(await tab.goBack(), null);
        await tab.waitForSelector('#tc-shopping');

        // A page load opens the closed section that holds the address's target.
        const settings = '#tc-page a[href^="' + list.split('?')[0] + '?"][href$="#tc-list-settings"]';
        await press(link('/list'));
        await tab.waitForSelector(settings);
        await tab.$eval(settings, a => a.click());
        await tab.waitForSelector('.tc-list-settings[open] input[name=name]', {visible:true});
        assert.equal(await tab.evaluate(() => window.kept), true, 'Opening the settings reloaded the page');

        // Changing the home world updates the page without leaving it.
        await press(link('/changelog'));
        await tab.click('.tc-world');
        await tab.waitForSelector('#tc-world-form select[name=home]', {timeout:20000});
        const next = await tab.evaluate(() => {
            const home = document.querySelector('#tc-world-form').elements.home;
            const option = [...home.options].find(option => option.value && option.value !== home.value);
            home.value = option.value;
            home.form.requestSubmit();
            return option.value;
        });
        await tab.waitForFunction(name => document.querySelector('.tc-world').textContent.includes(name), {timeout:30000}, next);
        assert.equal(await tab.evaluate(() => window.kept), true, 'Changing the home world reloaded the page');
        assert.equal(await tab.$('dialog[open]'), null);
        await tab.setCookie({name:'HOME_WORLD', value:world, url:base});

        // The same pages, loaded.
        for (const [name, [url, soft]] of Object.entries(seen)) {
            await tab.goto(url, {waitUntil:'load', timeout:120000});
            await ready();
            await settled();
            const hard = await shown();
            for (const key of Object.keys(soft)) {
                const [a, b] = [soft[key], hard[key]].map(value => JSON.stringify(value));
                let at = 0;
                while (a[at] && a[at] === b[at]) at += 1;
                if (a !== b) problems.push(name + ' ' + key + ' in place: …' + a.slice(Math.max(0, at - 40), at + 80) +
                    '… loaded: …' + b.slice(Math.max(0, at - 40), at + 80) + '…');
            }
        }
    } finally { await browser.close(); }
    assert.deepEqual(problems, []);
    console.log('Topcoat in-place account pages ok');
})().catch(error => { console.error(error); process.exitCode = 1; });
