'use strict';
// Browser extensions put their own elements at the top of <body> before the
// bundle runs. Hydration starts at the first child of <body>, so one foreign
// <svg> used to panic the client and leave a page that ignored every click.
//
// BASE_URL picks the server.
const assert = require('node:assert/strict');
const puppeteer = require('puppeteer');
const { createClassicNavigator } = require('./classic-navigation.cjs');

const BASE_URL = process.env.BASE_URL || 'http://127.0.0.1:8080';
const PATHS = ['/welcome?lang=cn', '/item/Gilgamesh/5057', '/flip-finder/Gilgamesh'];
// What gets injected, in order. Text is included because it is not an element.
const INJECTIONS = { none: [], svg: ['svg'], several: ['div', '#text', 'svg'] };

(async () => {
  const browser = await puppeteer.launch({ headless: true });
  try {
    for (const path of PATHS) {
      for (const [name, nodes] of Object.entries(INJECTIONS)) {
        const label = `${path} with ${name}`;
        const context = await browser.createBrowserContext();
        const page = await context.newPage();
        const errors = [];
        page.on('pageerror', (error) => errors.push(String(error)));
        await page.evaluateOnNewDocument((kinds) => {
          const observer = new MutationObserver(() => {
            if (!document.body) return;
            observer.disconnect();
            document.body.prepend(...kinds.map((kind) => {
              if (kind === '#text') return document.createTextNode(' ');
              const node = kind === 'svg'
                ? document.createElementNS('http://www.w3.org/2000/svg', 'svg')
                : document.createElement(kind);
              node.setAttribute('data-foreign', '');
              node.style.display = 'none';
              return node;
            }));
          });
          observer.observe(document, { childList: true, subtree: true });
        }, nodes);

        const navigate = await createClassicNavigator(page);
        await navigate(`${BASE_URL}${path}`, 60_000);
        // The extension still owns its nodes, so they must survive.
        const kept = await page.$$eval('body > [data-foreign]', (found) => found.length);
        assert.equal(kept, nodes.filter((kind) => kind !== '#text').length, label);
        // Server markup looks right even when the client is dead, so navigate.
        await page.evaluate(() => {
          window.__sameDocument = true;
          const link = document.createElement('a');
          link.href = '/about';
          document.body.append(link);
          link.click();
          link.remove();
        });
        await page.waitForFunction(() => location.pathname === '/about'
          && document.querySelector('main h1, h1')?.textContent.includes('Ultros'), { timeout: 30_000 });
        assert.equal(await page.evaluate(() => window.__sameDocument), true, `${label}: full reload`);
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
