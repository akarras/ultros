"use strict";

// The whole-site test trusts this market and its arithmetic. These check both by
// hand, without a server, so a wrong fixture is not mistaken for a wrong store.

const assert = require("node:assert/strict");
const test = require("node:test");
const {
  DAY, HOUR, WORLDS, boardStats, chartBuckets, createMarket, densityGrid, freeSecond, hourly, keys, saleStats, scope, select,
} = require("./native-store-fixture.cjs");

const { visibleText } = require("./native-store-checks.cjs");

const now = Date.UTC(2026, 11, 23) / 1000;
const sale = (soldAt, price, quantity = 1) => ({ soldAt, price, quantity });

test("the market is the same on every run", () => {
  assert.deepEqual(createMarket(now), createMarket(now));
});

test("no sale is close enough to a window's edge to change sides during a run", () => {
  for (const { soldAt } of createMarket(now).sales) {
    for (const days of [1, 2, 7, 30, 90]) {
      assert(Math.abs(now - soldAt - days * DAY) >= 2 * HOUR, `${(now - soldAt) / HOUR} hours old`);
    }
  }
});

test("an item never sells twice in one second", () => {
  const { sales } = createMarket(now);
  assert.equal(new Set(sales.map((row) => `${row.item}:${row.soldAt}`)).size, sales.length);
});

test("a live sale gets a second of its own", () => {
  const sales = [{ item: 5, soldAt: 100 }, { item: 5, soldAt: 99 }, { item: 6, soldAt: 98 }];
  assert.equal(freeSecond(sales, 5, 100), 98);
  assert.equal(freeSecond(sales, 5, 101), 101);
  assert.equal(freeSecond(sales, 7, 100), 100);
});

test("some calendar year has no sales, whenever the test runs", () => {
  for (let month = 0; month < 24; month++) {
    const at = Date.UTC(2026, month, 1) / 1000;
    const years = new Set(createMarket(at).sales.map((row) => new Date(row.soldAt * 1000).getUTCFullYear()));
    const span = Math.max(...years) - Math.min(...years) + 1;
    assert(years.size < span, `every year from ${Math.min(...years)} has sales`);
  }
});

test("a scope is a world, a datacenter or a region, and nothing else", () => {
  assert.deepEqual(scope("Gilgamesh"), [63]);
  assert.deepEqual(scope("Aether"), [63, 73]);
  assert.deepEqual(scope("North-America"), [63, 73, 77, 78]);
  assert.equal(WORLDS.length, 5);
  assert.throws(() => scope("Atlantis"));
});

test("a window includes its start and excludes its end", () => {
  const rows = [10, 20, 30].map((soldAt) => ({ ...sale(soldAt, 1), world: 63, item: 2, hq: false }));
  assert.deepEqual(select(rows, { worlds: [63], from: 10, to: 30 }).map((row) => row.soldAt), [10, 20]);
  assert.deepEqual(select(rows, { worlds: [73] }), []);
});

test("statistics use the lower median and round halves to even", () => {
  assert.deepEqual(saleStats([sale(1, 10, 3), sale(4, 20), sale(2, 40), sale(3, 20)]), {
    min_price: 10,
    median_price: 20,
    avg_price: 22, // 22.5
    num_sold: 4,
    last_sold_unix: 4,
    units_sold: 6,
    vwap: 18, // 110 / 6
    gil_volume: 110,
  });
  assert.equal(saleStats([sale(1, 10), sale(2, 30)]).median_price, 10);
});

test("chart buckets keep time order for open and close, and use the upper median", () => {
  const [first, second, ...rest] = chartBuckets(
    [sale(119, 30), sale(60, 10, 2), sale(90, 50), sale(100, 20), sale(120, 7)], 60);
  assert.deepEqual(first, {
    ts: 60, open: 10, high: 50, low: 10, close: 30, gil: 120, units: 5, sales: 4, p25: 20, p50: 30, p75: 50,
  });
  assert.deepEqual([second.ts, second.sales, second.open], [120, 1, 7]);
  assert.equal(rest.length, 0);
});

test("density counts each sale in one cell, the dearest in the last bin", () => {
  assert.deepEqual(densityGrid([sale(0, 100), sale(1, 109), sale(70, 104)], 60, 5), {
    low: 100, width: 2, cells: { "0:0": 1, "0:4": 1, "60:2": 1 },
  });
});

test("hours without sales are left out", () => {
  assert.deepEqual(hourly([sale(5 * HOUR, 9), sale(0, 10, 2), sale(1, 5)]), [
    { units: 3, gil: 25, vwap: 8 }, { units: 1, gil: 9, vwap: 9 },
  ]);
});

test("the same retainer on two worlds is two sellers", () => {
  const row = (world, retainerId, price, reviewedAt) => ({ world, retainerId, price, reviewedAt, quantity: 2 });
  assert.deepEqual(boardStats([row(63, "1", 5, 9), row(63, "1", 6, 8), row(73, "1", 7, 7)]), {
    alive_count: 3, alive_units: 6, distinct_retainers: 2, oldest_reviewed_unix: 7, floor_alive: 5,
  });
});

test("only what a visitor can read counts as page text", () => {
  const read = (html) => assert.equal(visibleText(html), "Floor 1,234 gil");
  read("<p>Floor</p><b>1,<!--hk-->234<!> gil</b>");
  read("<p>Floor <script>var a = '<b>9</b>';</script >1,234\n gil</p><STYLE>b { }</STYLE>");
  read("<!-- <script> --><i title='9 > 8'>Floor 1,234 gil</i><!-- 9 </script> -->");
  // As in a browser, removing one tag never joins its neighbours into another.
  assert.equal(visibleText("<scr<script>ipt>9"), "ipt>9");
});

test("keys are ordered by item, then normal before high quality", () => {
  const rows = [[10, true], [9, false], [10, false], [9, false]].map(([item, hq]) => ({ item, hq }));
  assert.deepEqual(keys(rows), [{ item: 9, hq: false }, { item: 10, hq: false }, { item: 10, hq: true }]);
});
