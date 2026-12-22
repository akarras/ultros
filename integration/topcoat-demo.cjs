'use strict';
// Signs in to the demo account and visits every private page with real-looking
// data on it. Fails if a page is empty, scrolls sideways or logs an error, and
// leaves screenshots to look at. The server needs `test-auth` and
// ULTROS_TEST_MARKET_ISOLATION=true. See docs/architecture/topcoat-beta.md.
//
//   PAGES='gil|alerts.*'  only these pages     THEMES=dark  SIZES=phone
//   KEEP=1                don't rebuild        FULL=1       whole page, not one screen
//   AXE=1                 also check every page for accessibility problems
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const puppeteer = require('puppeteer');
const base = process.env.BASE_URL || 'http://127.0.0.1:8080', world = process.env.TEST_WORLD || 'Gilgamesh';
const out = path.resolve(process.env.OUT || path.join(__dirname, 'artifacts/topcoat-demo'));
const {env} = process, listed = (value, all) => value ? value.split(',') : all;
const sizes = {desktop:{width:1440, height:900}, phone:{width:390, height:844, isMobile:true, hasTouch:true}};

// name: [address, selector, how many of them a filled page shows]
const pages = found => ({
    home: ['/', 'main h1', 1],
    listings: ['/retainers/listings', '#tc-retainer-report tr[data-item]', 30],
    undercuts: ['/retainers/undercuts?sort=gap', '#tc-retainer-report tr[data-item]', 8],
    retainer: [found.retainer, '#tc-retainer-report tr[data-item]', 5],
    manage: ['/retainers/edit', '#tc-manage [data-owned]', 7],
    profile: ['/profile', '#tc-profile [data-testid=profile-gil-summary]', 1],
    gil: ['/profile/gil', '#tc-ledger tbody tr', 30],
    lists: ['/list', 'a[href^="/list/"]', 6],
    food: [found.lists['Raid food for Tuesday'], '#tc-shopping [data-item]', 6],
    build: [found.lists['Raid food for Tuesday'] + '?mode=build', 'main h1', 1],
    recipes: [found.lists['Workshop orders'] + '?mode=build', '.tc-goal', 3],
    trip: [found.lists['Raid food for Tuesday'] + '?mode=routes', 'main h1', 1],
    activity: [found.lists['Raid food for Tuesday'] + '?mode=activity', 'main time', 5],
    share: [found.lists['Raid food for Tuesday'] + '?share=1', 'main form', 1],
    craft: [found.lists['Workshop orders'] + '?mode=craft', 'main h1', 1],
    workshop: [found.lists['Workshop orders'], '#tc-shopping [data-item]', 3],
    done: [found.lists['Glade cottage'], 'main h1', 1],
    viewer: [found.lists['Mika’s glamour board'], '#tc-shopping-rows tbody tr', 3],
    groups: ['/groups', 'a[href^="/groups/"]', 4],
    party: [found.groups['Tuesday Static'], 'main h1', 1],
    company: [found.groups['Lantern Company'] + '?tab=roles', 'main h1', 1],
    frozen: [found.groups['Old Novice Network'], 'main h1', 1],
    invites: [found.groups['Tuesday Static'] + '?tab=invites', 'main h1', 1],
    inbox: ['/alerts?tab=inbox', '#tc-inbox [data-event]', 9],
    rules: ['/alerts?tab=rules', '#tc-alerts li, #tc-alerts tbody tr', 9],
    destinations: ['/alerts?tab=destinations', '#tc-alerts li, #tc-alerts tbody tr', 4],
    newalert: ['/alerts?tab=new', '#tc-alerts form', 1],
    plugin: ['/plugin', 'main h1', 1],
    settings: ['/settings', 'main h1', 1],
    item: ['/item/' + world + '/5057', '#tc-answer', 1],
});

async function audit(tab) {
    await tab.evaluate(fs.readFileSync(require.resolve('axe-core/axe.min.js'), 'utf8'));
    return tab.evaluate(async () => (await axe.run(document, {runOnly:['wcag2a', 'wcag2aa', 'wcag21aa', 'wcag22aa']})).violations
        .map(rule => rule.id + ' (' + rule.nodes.length + ') ' + rule.nodes.slice(0, 3).map(node => node.target + ' ' +
            (node.any[0]?.data?.contrastRatio || node.any[0]?.message || node.failureSummary || '')).join(' | ')));
}

(async () => {
    const browser = await puppeteer.launch({headless:true, executablePath:env.CHROMIUM, timeout:180000, protocolTimeout:300000, args:['--no-sandbox',
        ...(env.PHONE_POINTER ? [] : ['--blink-settings=primaryHoverType=2,availableHoverTypes=2,primaryPointerType=4,availablePointerTypes=4'])]});
    const problems = [];
    try {
        const tab = await browser.newPage();
        await tab.setRequestInterception(true);
        tab.on('request', r => new URL(r.url()).origin === new URL(base).origin ? r.continue() : r.abort());
        const cookies = theme => tab.setCookie(...Object.entries({TOPCOAT:'1', HOME_WORLD:world, HIDE_ADS:'true', theme_mode:theme, LABS_DALAMUD:'true',
            ...(env.PALETTE ? {theme_palette:env.PALETTE} : {})}).map(([name, value]) => ({name, value, url:base})));
        await cookies('dark');
        const links = async (address, selector) => {
            await tab.goto(base + address, {waitUntil:'domcontentloaded', timeout:120000});
            return tab.$$eval(selector, nodes => nodes.map(a => [a.textContent.trim().replace(/\s+/g, ' '), a.getAttribute('href')]));
        };
        const named = (rows, kind) => new Proxy(rows, {get(_, name) {
            const row = rows.find(([label, href]) => label.includes(name) && new RegExp('^/' + kind + '/\\d+$').test(href));
            assert.ok(row, name + ' is missing from /' + kind);
            return row[1];
        }});
        await tab.goto(base + '/test/demo?redirect=/retainers/listings&world=' + world + (env.KEEP ? '&keep=1' : ''), {timeout:180000});
        assert.ok(await tab.$('.tc-tools[data-viewer]'), 'The demo account did not sign in: ' + await tab.evaluate(() => document.body.innerText.slice(0, 300)));
        const shop = await tab.$$eval('#tc-retainer-report .tc-seller-row a', nodes => nodes.find(a => a.textContent === 'Thimblewick')?.getAttribute('href'));
        assert.ok(shop, 'Thimblewick has no shelf');
        const found = {retainer:shop, lists:named(await links('/list', 'a[href^="/list/"]'), 'list'), groups:named(await links('/groups', 'a[href^="/groups/"]'), 'groups')};
        const wanted = Object.entries(pages(found)).filter(([name]) => !env.PAGES || new RegExp('^(?:' + env.PAGES + ')$').test(name));
        let name = '';
        tab.on('pageerror', e => problems.push(name + ': ' + e.message));
        for (const theme of listed(env.THEMES, ['dark', 'light'])) for (const size of listed(env.SIZES, ['desktop', 'phone'])) {
            const folder = path.join(out, theme + '-' + size);
            fs.mkdirSync(folder, {recursive:true});
            await cookies(theme);
            await tab.setViewport(sizes[size]);
            for (const [page, [address, selector, least]] of wanted) {
                name = page + ' ' + theme + ' ' + size;
                try {
                    const response = await tab.goto(base + address, {waitUntil:'domcontentloaded', timeout:120000});
                    if (response && response.status() >= 400) problems.push(name + ': HTTP ' + response.status());
                    await new Promise(done => setTimeout(done, Number(env.WAIT) || 1500));
                    const state = await tab.evaluate(selector => ({count:document.querySelectorAll(selector).length,
                        over:document.documentElement.scrollWidth - innerWidth}), selector);
                    if (state.count < least) problems.push(name + ': ' + state.count + ' of ' + least + ' ' + selector);
                    if (state.over > 1) problems.push(name + ': ' + state.over + 'px wider than the screen');
                    if (env.AXE) problems.push(...(await audit(tab)).map(found => name + ': ' + found));
                    await tab.screenshot({path:path.join(folder, page + '.png'), fullPage:!!env.FULL});
                } catch (error) { problems.push(name + ': ' + error.message.slice(0, 160)); }
            }
        }
    } finally { await browser.close(); }
    assert.deepEqual(problems, []);
    console.log('Topcoat demo account ok. Screenshots in ' + out);
})().catch(error => { console.error(error); process.exitCode = 1; });
