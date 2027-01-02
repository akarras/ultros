'use strict';
// A deploy restarts the market service, and for about a minute its reads answer
// 503. The item page asks for prices and chart data once, so until a reload it
// said "0 completed sales", showed a JSON parser error and lost its craft
// advice. The 503s are faked in the browser; the server is untouched.
//
// BASE_URL picks the server. ITEM_PATH must be a world page with
// recent undercuts.
const assert = require('node:assert/strict');
const puppeteer = require('puppeteer');
const { createClassicNavigator } = require('./classic-navigation.cjs');

const BASE_URL = process.env.BASE_URL || 'http://127.0.0.1:8080';
const ITEM_PATH = process.env.ITEM_PATH || '/item/Gilgamesh/5057';
const MARKET = /^\/api\/v1\/(cheapest|price_series|item_stats|floor_history)\//;
const FAILURES = 2;
// Any other item: its charts are asked for as soon as the player moves there.
const OTHER_PATH = process.env.OTHER_PATH || '/item/Gilgamesh/5106';
const sleep = (ms) => new Promise((done) => setTimeout(done, ms));

async function open(browser, answer) {
  const context = await browser.createBrowserContext();
  const page = await context.newPage();
  const seen = new Map();
  const paths = [];
  const errors = [];
  page.on('pageerror', (error) => errors.push(String(error)));
  await page.setRequestInterception(true);
  page.on('request', (request) => {
    const url = new URL(request.url());
    const kind = MARKET.exec(url.pathname)?.[1];
    if (!kind) return request.continue();
    const count = (seen.get(kind) || 0) + 1;
    seen.set(kind, count);
    paths.push(url.pathname);
    const status = answer(count);
    return status === 200 ? request.continue() : request.respond({
      status,
      contentType: 'text/plain',
      body: 'Still warming up with data, unable to serve requests.',
    });
  });
  const navigate = await createClassicNavigator(page);
  await navigate(`${BASE_URL}${ITEM_PATH}`, 60_000);
  return { page, seen, paths, errors, close: () => context.close() };
}

// The undercut plot is drawn only after the price series has loaded. The sales
// plot above it is no proof: it falls back to sales already in the page.
const CHART = '#market-history svg[role="img"]';
const hasChart = (page, timeout) => page
  .waitForSelector(CHART, { timeout })
  .then(() => true, () => false);

// A plain link the client router picks up, so the page is not reloaded.
const follow = (page, path) => page.evaluate((href) => {
  const link = document.createElement('a');
  link.href = href;
  document.querySelector('main').append(link);
  link.click();
}, path);

(async () => {
  const browser = await puppeteer.launch({ headless: true });
  try {
    const healthy = await open(browser, () => 200);
    assert(await hasChart(healthy.page, 30_000), 'the chart loads when nothing is wrong');
    await healthy.close();
    console.log('ok the item page draws its chart');

    const restart = await open(browser, (count) => (count <= FAILURES ? 503 : 200));
    assert(await hasChart(restart.page, 30_000), 'the chart loads once the market answers');
    for (const kind of ['cheapest', 'price_series', 'item_stats', 'floor_history']) {
      // Each read waits its own random extra, so the chart can come first.
      for (let i = 0; i < 20 && (restart.seen.get(kind) || 0) <= FAILURES; i += 1) await sleep(500);
      assert((restart.seen.get(kind) || 0) > FAILURES, `${kind} was asked again`);
    }
    assert.deepEqual(restart.errors, []);
    await restart.close();
    console.log('ok the item page recovers from a market restart');

    const old = ITEM_PATH.split('/').pop();
    const other = OTHER_PATH.split('/').pop();
    const down = await open(browser, () => 503);
    await sleep(3_000);
    await follow(down.page, OTHER_PATH);
    await sleep(2_000);
    for (const kind of ['item_stats', 'price_series', 'floor_history']) {
      assert(down.paths.some((path) => path.includes(`/${kind}/`) && path.endsWith(`/${other}`)),
        `${kind} of the new item does not wait for the old one`);
    }
    await follow(down.page, '/items');
    await sleep(1_000);
    down.paths.length = 0;
    await sleep(7_000);
    assert.deepEqual(down.paths.filter((path) => path.endsWith(`/${old}`) || path.endsWith(`/${other}`)), [],
      'nobody asks for an item page that is gone');
    assert.deepEqual(down.errors, []);
    await down.close();
    console.log('ok retries end when the player moves on');

    const broken = await open(browser, () => 500);
    assert.equal(await hasChart(broken.page, 8_000), false);
    for (const [kind, count] of broken.seen) assert.equal(count, 1, `${kind} 500 is final`);
    const text = await broken.page.$eval('main', (main) => main.innerText);
    assert.doesNotMatch(text, /expected value at line/, 'no parser error is shown');
    assert.deepEqual(broken.errors, []);
    await broken.close();
    console.log('ok other errors are not repeated');
  } finally {
    await browser.close();
  }
})().catch((error) => {
  console.error(error);
  process.exit(1);
});
