// Regression probe for the gear-set cards on `/items/jobset/<JOB>` losing
// their NQ/HQ totals on a direct (SSR + hydrate) load.
//
// The totals render outside any <Suspense>, so SSR ships the "—" placeholder
// with the cheapest-listings resource still pending, while the client has the
// resolved resource on its first render. tachys *adopts* the SSR text node
// during hydration without writing to it, so the DOM stayed on "—" even though
// the reactive graph held the real total — and only a later *change* to the
// value (switching worlds, hence a refetch) ever patched it in.
//
// Unit tests can't see this: it only exists in the SSR-payload/hydration seam.
// So we compare the same component reached two ways:
//
//   direct load  -> hydrated from SSR markup   (the broken path)
//   client nav   -> built fresh by the router  (the known-good path)
//
// The default hydration check accepts an empty market. --compare-topcoat
// requires a seeded market so the two renderers compare real totals.
const assert = require('node:assert/strict');
const puppeteer = require('puppeteer');
const { createClassicNavigator } = require('./classic-navigation.cjs');
const COMPARE_TOPCOAT = process.argv.includes('--compare-topcoat');

const BASE_URL = process.env.BASE_URL || 'http://127.0.0.1:8080';
const JOBSET = process.env.JOBSET || 'SAM';
const WORLD = process.env.WORLD || 'Gilgamesh';
const TIMEOUT_MS = Number(process.env.TIMEOUT_MS || 60000);
// Hydration + the cheapest-listings fetch both have to land before we read.
const SETTLE_MS = Number(process.env.SETTLE || 8000);

const ROUTE = `/items/jobset/${JOBSET}?world=${encodeURIComponent(WORLD)}`;

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

/**
 * Scrape one row per gear-set card: its heading plus the rendered NQ/HQ
 * totals. Match on the set detail URL. The number of chips before the set
 * name varies, and several different sets have the same piece count.
 */
function readCards() {
  const heading = [...document.querySelectorAll('h4')].find((el) =>
    /gear sets/i.test(el.textContent || ''),
  );
  if (!heading || !heading.nextElementSibling) return null;
  const seen = new Set();
  return [...heading.nextElementSibling.children].map((card) => {
    const link = card.querySelector('a[href^="/items/jobset/"][href*="/set/"]');
    const path = link?.pathname;
    if (!path || seen.has(path)) throw new Error('Missing or duplicate gear set URL: ' + path);
    seen.add(path);
    const lines = (card.innerText || '')
      .split('\n')
      .map((s) => s.trim())
      .filter(Boolean);
    const totalAfter = (label) => {
      const i = lines.findIndex((l) => l.toUpperCase() === label);
      if (i < 0 || !lines[i + 1]) throw new Error('Missing ' + label + ' on ' + path);
      return lines[i + 1];
    };
    return {
      path,
      name: link.innerText.trim(),
      nq: totalAfter('NQ TOTAL'),
      hq: totalAfter('HQ TOTAL'),
    };
  });
}

// On a local seeded server, compare the same job, market and quality
// totals with the server document, before client code can change a row.
async function compareTopcoat(page, classic) {
  await page.setCookie({ name: 'TOPCOAT', value: '1', url: BASE_URL });
  await page.setJavaScriptEnabled(false);
  const cards = [];
  const seen = new Set();
  let next = new URL(ROUTE, BASE_URL);
  while (next) {
    assert.equal(next.origin, new URL(BASE_URL).origin);
    assert.equal(next.pathname, new URL(ROUTE, BASE_URL).pathname);
    assert.equal(next.searchParams.get('world'), WORLD, 'Gear pagination lost the market');
    assert.equal(next.searchParams.get('page') ?? '1', String(seen.size + 1));
    assert.ok(!seen.has(next.href), 'Gear page repeated');
    seen.add(next.href);
    const response = await page.goto(next.href, { waitUntil: 'domcontentloaded' });
    assert.equal(response.status(), 200);
    assert.equal(response.headers()['x-ultros-renderer'], 'server');
    const result = await page.evaluate(() => {
      // Standalone pieces have their own table and pager on this page.
      const rows = [...document.querySelectorAll('#tc-jobset-sets tbody tr')];
      // The beta adds “(priced pieces/total pieces)” after partial costs.
      const price = (cell) => cell.innerText.trim().replace(/ \(\d+\/\d+\)$/, '');
      const cards = rows.map((row) => {
        const link = row.querySelector('th a[href*="/set/"]');
        return {
          path: link.pathname,
          name: link.innerText.trim(),
          nq: price(row.cells[4]),
          hq: price(row.cells[5]),
        };
      });
      const next = [...document.querySelectorAll('#tc-jobset-sets nav[aria-label="Gear pages"] a')]
        .find((link) => link.innerText.includes('Next'));
      const market = document.querySelector('#tc-jobset select[name="market"]').value;
      return { cards, next: next?.href, market };
    });
    assert.equal(result.market, WORLD);
    cards.push(...result.cards);
    assert.ok(result.cards.length && cards.length <= classic.length, 'Unexpected set count');
    next = result.next ? new URL(result.next) : null;
  }
  const byPath = (a, b) => a.path.localeCompare(b.path);
  assert.deepEqual(cards.sort(byPath), classic.slice().sort(byPath));
  console.log('[done] Topcoat and classic matched for ' + cards.length + ' gear sets');
}

async function main() {
  if (COMPARE_TOPCOAT) {
    assert.ok(['localhost', '127.0.0.1', '[::1]'].includes(new URL(BASE_URL).hostname));
  }
  const browser = await puppeteer.launch({
    headless: true,
    args: ['--no-sandbox', '--disable-dev-shm-usage'],
  });
  const failures = [];

  try {
    const page = await browser.newPage();
    page.setDefaultTimeout(TIMEOUT_MS);
    const navigate = await createClassicNavigator(page);
    const openClassic = async (path) => {
      const response = await navigate(new URL(path, BASE_URL).href, TIMEOUT_MS);
      assert.equal(response?.status(), 200, path);
      if (COMPARE_TOPCOAT) assert.equal(response.headers()['x-ultros-renderer'], 'leptos', path);
      await sleep(SETTLE_MS);
    };
    const { hostname } = new URL(BASE_URL);
    await page.setCookie({ name: 'HIDE_ADS', value: 'true', domain: hostname, path: '/' });
    if (COMPARE_TOPCOAT) {
      await page.setExtraHTTPHeaders({ 'Accept-Language': 'en-US' });
      await page.setCookie(
        { name: 'TOPCOAT', value: '0', url: BASE_URL },
        { name: 'PRICE_ZONE', value: WORLD, url: BASE_URL },
      );
    }

    // 1. Direct load: SSR markup, hydrated in place. This is the path that regressed.
    await openClassic(ROUTE);
    const hydrated = await page.evaluate(readCards);

    if (!hydrated) {
      throw new Error(`no "Gear sets" section rendered at ${ROUTE}`);
    }
    if (!hydrated.length) {
      throw new Error(`"Gear sets" section at ${ROUTE} rendered no cards`);
    }

    // 2. Client-side nav to the same route. Leaving and coming back rebuilds
    //    the cards through the router instead of hydrating them, so the
    //    resource value reaches the DOM the normal reactive way.
    await openClassic('/items');
    const navigated = await page.evaluate(async (route) => {
      const link = document.createElement('a');
      link.href = route;
      document.body.appendChild(link);
      link.dispatchEvent(
        new MouseEvent('click', { bubbles: true, cancelable: true, view: window, button: 0 }),
      );
      // The router updates history asynchronously — poll rather than read
      // location straight back, which still shows the old URL.
      const deadline = Date.now() + 10000;
      while (Date.now() < deadline && location.pathname === '/items') {
        await new Promise((r) => setTimeout(r, 100));
      }
      link.remove();
      return location.pathname;
    }, ROUTE);
    if (navigated !== new URL(ROUTE, BASE_URL).pathname) {
      throw new Error(`client-side navigation to ${ROUTE} did not take (at ${navigated})`);
    }
    await sleep(SETTLE_MS);
    if (COMPARE_TOPCOAT) assert.equal(new URL(page.url()).searchParams.get('world'), WORLD);
    const fresh = await page.evaluate(readCards);
    if (!fresh || !fresh.length) {
      throw new Error(`"Gear sets" section rendered no cards after client-side nav`);
    }

    // 3. Both visits must show the same sets and prices in any order.
    const freshByPath = new Map(fresh.map((c) => [c.path, c]));
    for (const card of hydrated) {
      const other = freshByPath.get(card.path);
      if (!other) {
        failures.push(card.path + ' was missing after client-side navigation');
        continue;
      }
      freshByPath.delete(card.path);
      if (card.nq !== other.nq || card.hq !== other.hq) {
        failures.push(
          `"${card.name}" (${card.path}) direct load showed NQ=${card.nq} HQ=${card.hq}, ` +
            `client-side nav showed NQ=${other.nq} HQ=${other.hq}`,
        );
      }
    }
    for (const path of freshByPath.keys()) failures.push(path + ' was missing on direct load');

    const withPrices = fresh.filter((c) => c.nq !== '—' || c.hq !== '—').length;
    console.log(
      `[info] ${hydrated.length} card(s) on direct load, ${fresh.length} after client-side nav, ` +
        `${withPrices} with price data`,
    );
    if (COMPARE_TOPCOAT) {
      assert.ok(fresh.some(card => /^[1-9][\d,]*$/.test(card.nq)),
        'Seed at least one priced gear set for ' + JOBSET + ' on ' + WORLD);
      await compareTopcoat(page, fresh);
    }
    if (!withPrices) {
      console.log('[info] no market data for this job set — differential is vacuous here');
    }
  } finally {
    await browser.close();
  }

  if (failures.length) {
    console.error(`[fail] ${failures.length} gear-set card(s) differed across visits`);
    for (const f of failures) console.error(`  - ${f}`);
    process.exit(1);
  }
  console.log('[done] gear-set card totals survive hydration');
}

main().catch((err) => {
  console.error(`[fail] ${err && err.stack ? err.stack : err}`);
  process.exit(1);
});
