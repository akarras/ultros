'use strict';
// Leaving a page through an in-site redirect, or for an address that does not
// exist, must land on a working page. Both used to wake the outgoing page's
// closed popovers after the router had disposed their signals: the client
// panicked and stayed on an empty page.
//
// BASE_URL picks the server. REPEAT runs each trip more than once, because the
// crash depends on timing.
const assert = require('node:assert/strict');
const puppeteer = require('puppeteer');
const { createClassicNavigator } = require('./classic-navigation.cjs');

const BASE_URL = process.env.BASE_URL || 'http://127.0.0.1:8080';
const REPEAT = Number(process.env.REPEAT || 3);
const TRIPS = [
  { from: '/item/Gilgamesh/5057', to: '/analyzer/Gilgamesh?profit=5', path: '/flip-finder/Gilgamesh', ready: '[data-grid-saved-views], .sticky-bar-button' },
  { from: '/flip-finder/Gilgamesh', to: '/analyzer/Cactuar', path: '/flip-finder/Cactuar', ready: '[data-grid-saved-views], .sticky-bar-button' },
  { from: '/item/Gilgamesh/5057', to: '/no-such-page/here', path: '/no-such-page/here', ready: 'h1' },
  { from: '/flip-finder/Gilgamesh', to: '/no-such-page/here', path: '/no-such-page/here', ready: 'h1' },
];

const clickLink = (page, href) => page.evaluate((target) => {
  const link = document.createElement('a');
  link.href = target;
  document.body.append(link);
  link.click();
  link.remove();
}, href);

(async () => {
  const browser = await puppeteer.launch({ headless: true });
  try {
    for (const trip of TRIPS) {
      for (let run = 0; run < REPEAT; run += 1) {
        const context = await browser.createBrowserContext();
        const page = await context.newPage();
        await page.setViewport({ width: 1280, height: 900 });
        const errors = [];
        page.on('pageerror', (error) => errors.push(String(error)));
        const navigate = await createClassicNavigator(page);
        await navigate(`${BASE_URL}${trip.from}`, 60_000);
        // The outgoing page has to be complete, popovers included.
        await page.waitForSelector('.market-chart-toolbar, .sticky-bar-button', { timeout: 60_000 });

        const label = `${trip.from} -> ${trip.to} (run ${run + 1})`;
        await clickLink(page, trip.to);
        await page.waitForFunction((path) => location.pathname === path, { timeout: 30_000 }, trip.path);
        await page.waitForSelector(trip.ready, { timeout: 30_000 });
        // A dead client keeps the old DOM, so prove it still navigates.
        await clickLink(page, '/about');
        await page.waitForFunction(() => location.pathname === '/about'
          && document.title.startsWith('About'), { timeout: 30_000 });
        assert.deepEqual(errors, [], label);
        console.log(`ok ${label}`);
        await context.close();
      }
    }
  } finally {
    await browser.close();
  }
})().catch((error) => {
  console.error(error);
  process.exit(1);
});
