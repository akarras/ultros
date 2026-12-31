// The plain item page, `/item/ID`, is the address search engines keep. Everybody
// who asks for it in one language must see one region, wherever they connect
// from, unless they picked a region themselves.
//
//  1. a visitor's country changes neither the prices nor the links of the page,
//     and codes without a country (`XX`, `T1`, `EU`) are not an error,
//  2. visitors from elsewhere are offered their own region, and one click
//     switches the page and is remembered,
//  3. a saved home world or price zone still decides, and stays in the links,
//  4. links to items and recipes use the plain address where it shows the same,
//     and JavaScript does not change the canonical address,
//  5. every one of these pages hydrates.
//
//   BASE_URL=http://127.0.0.1:8080 node ./item-region.cjs
const assert = require('node:assert/strict');
const puppeteer = require('puppeteer');

const BASE_URL = process.env.BASE_URL || 'http://127.0.0.1:8080';
// Craftable, so the page links to recipes.
const ITEM_ID = process.env.ITEM_ID || '5057';
const TIMEOUT = Number(process.env.TIMEOUT_MS || 60000);

/** A first visit from `country`, or a returning one with `cookies`. */
async function visit(browser, path, { country, language = 'en-US', cookies = {} }) {
  const context = await browser.createBrowserContext();
  const page = await context.newPage();
  await page.setExtraHTTPHeaders({ 'CF-IPCountry': country, 'Accept-Language': language });
  await page.setCookie(...Object.entries({ HIDE_ADS: 'true', ...cookies })
    .map(([name, value]) => ({ name, value, url: BASE_URL })));
  const problems = [];
  const zones = [];
  page.on('pageerror', (error) => problems.push(String(error)));
  page.on('console', (message) => {
    if (/panicked|entered unreachable|hydration error/i.test(message.text())) problems.push(message.text());
  });
  page.on('request', (request) => {
    const zone = /\/api\/v1\/cheapest\/([^?]+)/.exec(request.url());
    if (zone) zones.push(decodeURIComponent(zone[1]));
  });
  const response = await page.goto(BASE_URL + path, { waitUntil: 'domcontentloaded', timeout: TIMEOUT });
  assert.equal(response.status(), 200, `${path} from ${country}`);
  // The boot watchdog removes its bar once the page has hydrated.
  await page.waitForFunction(() => !document.getElementById('boot-progress'), { timeout: TIMEOUT });
  return { page, problems, zones, html: await response.text(), close: () => context.close() };
}

const hrefs = (page, prefix) => page.$$eval('a[href]', (links, prefix) =>
  links.map((link) => link.getAttribute('href')).filter((href) => href.startsWith(prefix)), prefix);
const OFFER = '[data-testid="item-region-offer"]';
const shows = (page, zone) => page.waitForFunction((zone) => document.title.includes(zone), { timeout: TIMEOUT }, zone);
const canonical = (page) => page.$$eval('link[rel="canonical"]', (links) => links.map((link) => link.getAttribute('href')));
/** Links into the page's own market menu name their world on purpose. */
const related = (page) => page.$$eval('#related a[href]', (links) => links.map((link) => link.getAttribute('href')));

(async () => {
  const browser = await puppeteer.launch({ headless: true, args: ['--no-sandbox', '--disable-dev-shm-usage'] });
  let failed = 0;
  const check = async (name, test) => {
    try {
      await test();
      console.log(`PASS ${name}`);
    } catch (error) {
      failed += 1;
      console.log(`FAIL ${name}\n${error.stack}`);
    }
  };
  const plain = `/item/${ITEM_ID}`;

  for (const country of ['US', 'XX', 'T1', 'EU']) {
    await check(`English from ${country}: North America, nothing to offer`, async () => {
      const { page, problems, html, close } = await visit(browser, plain, { country });
      assert.match(html, /<title>[^<]*North-America/);
      await page.waitForFunction(() => document.querySelectorAll('#related a[href^="/item/"]').length > 0, { timeout: TIMEOUT });
      assert.equal(await page.$(OFFER), null);
      const links = await related(page);
      assert.deepEqual(links.filter((href) => /^\/item\/[^/]+\//.test(href)), [], 'item links name no world');
      assert(links.some((href) => /^\/recipe\/\d+$/.test(href)), `plain recipe links: ${links}`);
      assert.deepEqual(links.filter((href) => /^\/recipe\/.*\?/.test(href)), [], 'recipe links carry no settings');
      assert.deepEqual(await canonical(page), [`https://ultros.app${plain}`]);
      assert.deepEqual(problems, []);
      await close();
    });
  }

  await check('the canonical address is the one that was asked for', async () => {
    for (const [path, address] of [['/items', '/items'], [`${plain}?lang=ja`, `${plain}?lang=ja`], [`/item/Europe/${ITEM_ID}`, plain]]) {
      const { page, problems, close } = await visit(browser, path, { country: 'US' });
      await page.waitForFunction(() => new URLSearchParams(location.search).has('lang'), { timeout: TIMEOUT });
      assert.deepEqual(await canonical(page), [`https://ultros.app${address}`], path);
      assert.deepEqual(problems, []);
      await close();
    }
  });

  await check('English from Germany: North America, and one click to Europe', async () => {
    const { page, problems, zones, html, close } = await visit(browser, plain, { country: 'DE' });
    assert.match(html, /<title>[^<]*North-America/);
    assert.match(html, /item-region-offer/, 'the offer is in the server HTML');
    await page.waitForFunction(() => document.querySelectorAll('#related a[href^="/item/"]').length > 0, { timeout: TIMEOUT });
    assert.deepEqual((await related(page)).filter((href) => /^\/item\/[^/]+\//.test(href)), []);
    assert.deepEqual([...new Set(zones)], ['North-America'], 'one zone for all prices on the page');
    await page.click(`${OFFER} button`);
    await shows(page, 'Europe');
    await page.waitForFunction((offer) => !document.querySelector(offer), { timeout: TIMEOUT }, OFFER);
    assert.equal(new URL(page.url()).pathname, plain);
    await page.waitForFunction(() => [...document.querySelectorAll('#related a[href^="/item/"]')]
      .every((link) => link.getAttribute('href').startsWith('/item/Europe/')), { timeout: TIMEOUT });
    assert(zones.includes('Europe'));
    await page.reload({ waitUntil: 'domcontentloaded', timeout: TIMEOUT });
    await shows(page, 'Europe');
    assert.equal(await page.$(OFFER), null);
    assert.deepEqual(problems, []);
    await close();
  });

  await check('German: Europe, also from America', async () => {
    for (const country of ['DE', 'US']) {
      const { page, problems, html, close } = await visit(browser, plain, { country, language: 'de-DE' });
      assert.match(html, /<title>[^<]*Europe/);
      assert.equal(Boolean(await page.$(OFFER)), country === 'US');
      assert.deepEqual(problems, []);
      await close();
    }
  });

  await check('a saved home world or price zone decides', async () => {
    for (const cookies of [{ HOME_WORLD: 'Cerberus' }, { PRICE_ZONE: 'Europe' }, { HOME_WORLD: 'Gilgamesh', PRICE_ZONE: 'Europe' }]) {
      const { page, problems, html, close } = await visit(browser, plain, { country: 'US', cookies });
      assert.match(html, /<title>[^<]*Europe/, JSON.stringify(cookies));
      assert.equal(await page.$(OFFER), null);
      await page.waitForFunction(() => document.querySelectorAll('#related a[href^="/item/Europe/"]').length > 0, { timeout: TIMEOUT });
      assert.deepEqual(problems, []);
      await close();
    }
  });

  await check('a world in the address is unchanged', async () => {
    const { page, problems, html, close } = await visit(browser, `/item/Cerberus/${ITEM_ID}`, { country: 'DE' });
    assert.match(html, /<title>[^<]*Cerberus/);
    assert.equal(await page.$(OFFER), null);
    // From here a visitor in Europe keeps to Europe.
    await page.waitForFunction(() => document.querySelectorAll('#related a[href^="/item/Europe/"]').length > 0, { timeout: TIMEOUT });
    assert((await related(page)).some((href) => /^\/recipe\/\d+\?world=Cerberus$/.test(href)));
    assert.deepEqual(problems, []);
    await close();
  });

  await check('the plain recipe page plans for the same region', async () => {
    const from = await visit(browser, plain, { country: 'DE' });
    await from.page.waitForSelector('#related a[href^="/recipe/"]', { timeout: TIMEOUT });
    const recipe = (await related(from.page)).find((href) => href.startsWith('/recipe/'));
    await from.close();
    for (const country of ['US', 'DE']) {
      const { page, problems, close } = await visit(browser, recipe, { country });
      const analyzer = await page.$eval('[data-testid="recipe-planner"] a[href^="/recipe-analyzer/"]', (link) => link.getAttribute('href'));
      const worlds = await page.evaluate(() => fetch('/api/v1/world_data').then((response) => response.json()));
      const america = worlds.regions.find((region) => region.name === 'North-America')
        .datacenters.flatMap((datacenter) => datacenter.worlds.map((world) => world.name));
      assert(america.includes(analyzer.split(/[/?]/)[2]), analyzer);
      assert.deepEqual((await hrefs(page, '/item/')).filter((href) => /^\/item\/[^/]+\//.test(href)), []);
      assert.deepEqual(problems, []);
      await close();
    }
  });

  await browser.close();
  process.exit(failed ? 1 : 0);
})();
