"use strict";

/**
 * What the site must answer about the stand-in market: every analytics endpoint
 * and the pages built on them. Expected values come from the fixture alone.
 */

const assert = require("node:assert/strict");
const {
  DAY, HOUR, WORLDS, boardStats, chartBuckets, densityGrid, hourly, keys, saleStats, scope, select,
} = require("./native-store-fixture.cjs");

const unix = () => Math.floor(Date.now() / 1000);
const byItem = (a, b) => a.item_id - b.item_id || Number(a.hq) - Number(b.hq);
const pick = (row, fields) => Object.fromEntries(fields.map((field) => [field, row[field]]));
const seconds = (timestamp) => Date.parse(`${timestamp}Z`) / 1000;
const near = (actual, expected, label) =>
  assert(Math.abs(actual - expected) <= Math.abs(expected) * 1e-5 + 1e-3, `${label}: ${actual}, expected ${expected}`);

const cheapestOf = (feed, worlds, item, hq) =>
  select(feed.listings, { worlds, item, hq }).reduce((best, row) => (row.price < best.price ? row : best));

/** One world, its datacenter, its region, and a world outside all three. */
const SCOPES = ["Gilgamesh", "Aether", "North-America", "Cerberus"];

/**
 * @param api `get(path)` and `post(path, body)` return parsed JSON and fail on
 *   anything but 200. `status(path)` returns the status code.
 * @param feed the stand-in's current `sales` and `listings`
 * @param rounded ClickHouse keeps whole gil for the average price of an hour,
 *   so its gil volumes can be short by up to one gil for each unit sold
 * @returns {[string, () => Promise<void>][]}
 */
function apiChecks(api, feed, { rounded = false } = {}) {
  const checks = [];
  const add = (name, test) => checks.push([name, test]);
  const sameGil = (actual, expected, units, label) =>
    assert(actual <= expected && expected - actual <= (rounded ? units : 0),
      `${label}: ${actual} gil, expected ${expected}`);
  const recent = (worlds, age, more = {}) => select(feed.sales, { worlds, from: unix() - age, ...more });
  const cheapest = (worlds, item, hq) => cheapestOf(feed, worlds, item, hq);

  for (const name of SCOPES) {
    const worlds = scope(name);

    add(`sale_stats ${name}, all four windows`, async () => {
      for (const days of [1, 7, 30, 90]) {
        const sales = recent(worlds, days * DAY);
        const expected = keys(sales).map(({ item, hq }) => ({
          item_id: item, hq, ...saleStats(select(sales, { worlds, item, hq })),
        }));
        const { stats } = await api.get(`/api/v1/sale_stats/${name}?window=${days}`);
        assert.deepEqual(
          stats.sort(byItem).map((row) => pick(row, Object.keys(expected[0]))), expected, `${days} days`);
      }
    });

    add(`listing_stats ${name}`, async () => {
      const { stats } = await api.get(`/api/v1/listing_stats/${name}`);
      const listings = select(feed.listings, { worlds });
      const expected = keys(listings).map(({ item, hq }) => ({
        item_id: item, hq, ...boardStats(select(listings, { worlds, item, hq })),
      }));
      assert.deepEqual(stats.sort(byItem).map((row) => pick(row, Object.keys(expected[0]))), expected);
    });

    add(`market_pulse ${name}`, async () => {
      const pulse = await api.get(`/api/v1/market_pulse/${name}`);
      const day = (sales) => sales.reduce(
        (total, { price, quantity }) => [total[0] + 1, total[1] + quantity, total[2] + price * quantity], [0, 0, 0]);
      const today = day(recent(worlds, DAY));
      const yesterday = day(recent(worlds, 2 * DAY, { to: unix() - DAY }));
      assert.deepEqual(
        [pulse.sales_today, pulse.unit_volume_today, pulse.gil_volume_today], today, "today");
      assert.deepEqual(
        [pulse.sales_yesterday, pulse.unit_volume_yesterday, pulse.gil_volume_yesterday], yesterday, "yesterday");
      assert.equal(pulse.active_listings, select(feed.listings, { worlds }).length, "active listings");
      assert(!pulse.sales_unavailable && !pulse.listings_unavailable, "marked unavailable");
    });

    add(`cheapest ${name}`, async () => {
      const { cheapest_listings: rows } = await api.get(`/api/v1/cheapest/${name}`);
      assert.deepEqual(rows.sort(byItem), keys(select(feed.listings, { worlds })).map(({ item, hq }) => {
        const best = cheapest(worlds, item, hq);
        return { item_id: item, hq, cheapest_price: best.price, world_id: best.world };
      }));
    });
  }

  // The item page asks for no range at all, which means everything ever sold.
  const ranges = [["all history", undefined], ["30 days", 30 * DAY], ["7 days", 7 * DAY]];
  for (const [label, age] of ranges) {
    for (const [name, quality] of [["Gilgamesh", "any"], ["North-America", "hq"], ["Cerberus", "nq"]]) {
      const worlds = scope(name);
      const window = {
        worlds, item: 5057,
        ...(age && { from: unix() - age }),
        ...(quality !== "any" && { hq: quality === "hq" }),
      };
      const query = `hq=${quality}${age ? `&from=${window.from}` : ""}`;

      add(`price_series ${name} ${quality}, ${label}`, async () => {
        const chart = await api.get(`/api/v1/price_series/${name}/5057?${query}`);
        const sales = select(feed.sales, window);
        assert.deepEqual(chart.series.map(({ id }) => id).sort((a, b) => a - b), worlds);
        for (const { id, buckets } of chart.series) {
          assert.deepEqual(
            buckets.map((bucket) => ({ ...bucket, ts: seconds(bucket.ts) })),
            chartBuckets(select(sales, { worlds: [id] }), chart.bucket_seconds), `world ${id}`);
        }
        const dot = (world, at, price, quantity, hq) => [world, at, price, quantity, hq].join(" ");
        assert.deepEqual(
          chart.raw.map((row) =>
            dot(row.world_id, seconds(row.sold_date), row.price_per_item, row.quantity, row.hq)).sort(),
          sales.map((row) => dot(row.world, row.soldAt, row.price, row.quantity, row.hq)).sort(), "raw sales");
      });

      add(`price_density ${name} ${quality}, ${label}`, async () => {
        const grid = await api.get(`/api/v1/price_density/${name}/5057?${query}`);
        const expected = densityGrid(select(feed.sales, window), grid.bucket_seconds, grid.price_bins);
        assert.equal(grid.price_lo, expected.low);
        near(grid.bin_width, expected.width, "bin width");
        assert.deepEqual(
          Object.fromEntries(grid.cells.map(({ ts, bin, n }) => [`${seconds(ts)}:${bin}`, n])), expected.cells);
      });
    }
  }

  add("price_series grouped by datacenter counts both worlds once", async () => {
    const { series, bucket_seconds: width } =
      await api.get("/api/v1/price_series/Aether/5057?group=datacenter");
    assert.equal(series.length, 1);
    assert.deepEqual(
      series[0].buckets.map((bucket) => ({ ...bucket, ts: seconds(bucket.ts) })),
      chartBuckets(select(feed.sales, { worlds: scope("Aether"), item: 5057 }), width));
  });

  for (const direction of ["rising", "falling", "volume", "gil"]) {
    add(`movers Gilgamesh ${direction}`, async () => {
      const { items } = await api.get(`/api/v1/movers/Gilgamesh?direction=${direction}`);
      const sales = recent([63], DAY);
      const expected = keys(sales).map(({ item, hq }) => {
        const hours = hourly(select(sales, { worlds: [63], item, hq }));
        const [first, last] = [hours[0].vwap, hours.at(-1).vwap];
        return {
          item_id: item, hq, price_now: last,
          volume_24h: hours.reduce((total, hour) => total + hour.units, 0),
          gil_volume_24h: hours.reduce((total, hour) => total + hour.gil, 0),
          change: ((last - first) / first) * 100,
          prices: hours.map((hour) => hour.vwap),
        };
      });
      const found = Object.fromEntries(items.map((row) => [`${row.item_id}:${row.hq}`, row]));
      assert.equal(items.length, expected.length);
      for (const { change, prices, gil_volume_24h: gil, ...row } of expected) {
        const actual = found[`${row.item_id}:${row.hq}`];
        sameGil(actual.gil_volume_24h, gil, row.volume_24h, `item ${row.item_id}`);
        assert.deepEqual(pick(actual, Object.keys(row)), row);
        near(actual.pct_change_24h, change, "change");
        assert.deepEqual(actual.sparkline.filter(Boolean), prices, "sparkline");
      }
      const order = {
        rising: (row) => -row.pct_change_24h, falling: (row) => row.pct_change_24h,
        volume: (row) => -row.volume_24h, gil: (row) => -row.gil_volume_24h,
      }[direction];
      assert.deepEqual(items.map(order), items.map(order).sort((a, b) => a - b), "order");
    });
  }

  add("movers North-America lists only items that trade enough gil", async () => {
    const worlds = scope("North-America");
    const sales = recent(worlds, DAY);
    const { items } = await api.get("/api/v1/movers/North-America?direction=gil");
    const expected = keys(sales)
      .map(({ item, hq }) => {
        const { num_sold: count, units_sold, gil_volume } = saleStats(select(sales, { worlds, item, hq }));
        return { count, row: { item_id: item, hq, volume_24h: units_sold, gil_volume_24h: gil_volume } };
      })
      .filter(({ count, row }) => count >= 10 && row.gil_volume_24h >= 1_000_000)
      .map(({ row }) => row)
      .sort((a, b) => b.gil_volume_24h - a.gil_volume_24h);
    assert.equal(expected.length, 2, "the fixture should have two of these");
    assert.deepEqual(items.map((row) => [row.item_id, row.hq, row.volume_24h]),
      expected.map((row) => [row.item_id, row.hq, row.volume_24h]));
    expected.forEach((row, index) =>
      sameGil(items[index].gil_volume_24h, row.gil_volume_24h, row.volume_24h, `item ${row.item_id}`));
  });

  add("sparklines", async () => {
    const items = [[5057, true], [5106, false]];
    const { series } = await api.post("/api/v1/sparklines/Gilgamesh", { items, hours: 24 });
    assert.equal(series.length, 2);
    for (const [index, [item, hq]] of items.entries()) {
      const prices = hourly(recent([63], DAY, { item, hq })).map((hour) => hour.vwap);
      assert.deepEqual(series[index].points.filter(Boolean), prices);
      assert.deepEqual([series[index].first_price, series[index].last_price], [prices[0], prices.at(-1)]);
    }
  });

  add("market_heat", async () => {
    const { categories } = await api.get("/api/v1/market_heat/Gilgamesh");
    const sales = recent([63], DAY);
    // Everything in the fixture is a crafting material, so in the fourth band.
    const busy = categories.filter((category) => category.item_count > 0);
    assert.deepEqual(busy.map((category) => [category.category_id, category.item_count]),
      [[4, new Set(sales.map((sale) => sale.item)).size]]);
    const { gil_volume, units_sold } = saleStats(sales);
    sameGil(busy[0].gil_volume_24h, gil_volume, units_sold, "band");
  });

  // These drop outliers first, so only the totals and bounds are predictable.
  const cleaned = (sales, { count, kept, vwap }) => {
    const prices = sales.map((sale) => sale.price);
    assert.equal(count, sales.length, "sales");
    assert(kept > sales.length / 2 && kept <= sales.length, `kept ${kept} of ${sales.length}`);
    assert(vwap >= Math.min(...prices) && vwap <= Math.max(...prices), `vwap ${vwap}`);
  };
  add("item_stats", async () => {
    const { variants } = await api.get("/api/v1/item_stats/Gilgamesh/5057");
    assert.deepEqual(variants.map(({ hq }) => hq), [false, true]);
    for (const row of variants) {
      cleaned(recent([63], 30 * DAY, { item: 5057, hq: row.hq }), {
        count: row.sample_size_30d, kept: row.cleaned_sample_size_30d, vwap: row.vwap_30d,
      });
    }
  });
  add("resale_quality", async () => {
    for (const days of [7, 30, 90]) {
      const { rows } = await api.post("/api/v1/resale_quality/Gilgamesh", {
        items: [[5057, false], [5106, false]], window_days: days,
      });
      assert.deepEqual(rows.map((row) => row.item_id).sort((a, b) => a - b), [5057, 5106]);
      for (const row of rows) {
        cleaned(recent([63], days * DAY, { item: row.item_id, hq: false }), {
          count: row.sample_size, kept: Math.round(row.sales_per_day * days), vwap: row.vwap,
        });
      }
    }
  });
  add("trends", async () => {
    for (const days of [7, 30, 90]) {
      const { items } = await api.get(`/api/v1/trends/Gilgamesh?window=${days}`);
      const sales = recent([63], days * DAY);
      assert.deepEqual(items.sort(byItem).map((row) => [row.item_id, row.hq]),
        keys(sales).map(({ item, hq }) => [item, hq]));
      for (const row of items) {
        const mine = select(sales, { worlds: [63], item: row.item_id, hq: row.hq });
        cleaned(mine, { count: mine.length, kept: row.sales_in_window, vwap: row.vwap_window });
        assert.equal(row.price, cheapest([63], row.item_id, row.hq).price, "listing");
        assert(row.sparkline_24h.some(Boolean), "sparkline");
      }
    }
  });
  add("best_deals buys in the cheapest world", async () => {
    // Behemoth is the dearest world in the region and Gilgamesh the cheapest.
    const deals = await api.get("/api/v1/best_deals/Behemoth");
    const deal = deals.find((row) => row.item_id === 5106);
    assert(deal, `no deal for 5106 in ${JSON.stringify(deals)}`);
    const best = cheapest(scope("North-America"), 5106, false);
    assert.deepEqual([deal.buy_price, deal.world_id], [best.price, best.world]);
    assert(deal.profit > 0);
    cleaned(recent([78], 30 * DAY, { item: 5106 }), {
      count: deal.sample_size_30d, kept: deal.sample_size_30d, vwap: deal.vwap_30d,
    });
  });

  add("recentSales, newest first", async () => {
    const { sales } = await api.get("/api/v1/recentSales/Gilgamesh");
    assert.deepEqual(sales.map((row) => [row.item_id, row.hq]),
      keys(select(feed.sales, { worlds: [63] })).map(({ item, hq }) => [item, hq]));
    for (const row of sales) {
      const expected = select(feed.sales, { worlds: [63], item: row.item_id, hq: row.hq })
        .sort((a, b) => b.soldAt - a.soldAt).slice(0, row.sales.length);
      assert.deepEqual(row.sales.map((sale) => [sale.price_per_unit, seconds(sale.sale_date)]),
        expected.map((sale) => [sale.price, sale.soldAt]));
    }
  });

  return checks;
}

/** Without imported history, observations start with capture seconds ago. */
function newHistoryChecks(api, feed) {
  const checks = [];
  const add = (name, test) => checks.push([name, test]);
  const cheapest = (worlds, item, hq) => cheapestOf(feed, worlds, item, hq);
  for (const name of ["Gilgamesh", "North-America"]) {
    add(`floor_history ${name}, from the first observation`, async () => {
      for (const hq of [false, true]) {
        const history = await api.get(`/api/v1/floor_history/${name}/5057?hq=${hq ? "hq" : "nq"}`);
        assert(history.from > unix() - HOUR, `starts at ${history.from}`);
        assert.equal(history.points.at(-1)?.price, cheapest(scope(name), 5057, hq).price);
      }
    });
  }
  add("floor_history batch marks the time before capture as unknown", async () => {
    const to = unix() - 1;
    const { series } = await api.post("/api/v1/floor_history/Aether", {
      item_ids: [5056, 5057], from: to - 6 * HOUR, to, interval: "hourly",
    });
    assert.equal(series.length, 4);
    for (const row of series) {
      const { price } = cheapest(scope("Aether"), row.item_id, row.hq);
      assert.equal(row.history.points.at(-1).price, price);
      assert.equal(row.history.points[0].price, null);
      assert.equal(row.unknown_timestamps[0], to - 6 * HOUR);
      assert(row.bounds.unknown_secs > 5 * HOUR && row.bounds.known_secs > 0, JSON.stringify(row.bounds));
    }
  });
  add("undercut_pressure reports where its coverage starts", async () => {
    const pressure = await api.get("/api/v1/undercut_pressure/Gilgamesh/5057");
    assert.equal(pressure.world_id, 63);
    assert(pressure.coverage_from > unix() - HOUR, `covered from ${pressure.coverage_from}`);
  });
  add("listing windows are refused until they are covered", async () => {
    // One day of listing history does not exist yet, so there is no right answer.
    assert.equal(await api.status("/api/v1/listing_stats/Gilgamesh?window=1"), 503);
  });

  return checks;
}

/** With `past` imported, every window reaches back to before capture. */
function oldHistoryChecks(api, feed, past) {
  const checks = [];
  const add = (name, test) => checks.push([name, test]);
  const windowOf = async (days, item) => {
    const { stats } = await api.get(`/api/v1/listing_stats/Gilgamesh?window=${days}`);
    return stats.find((row) => row.item_id === item && !row.hq).window;
  };
  for (const [days, { matched, ...expected }] of Object.entries(past.windows)) {
    add(`listing window of ${days} days`, async () => {
      const window = await windowOf(days, past.item);
      assert.deepEqual(pick(window, Object.keys(expected)), expected);
      assert.equal(window.matches.matched, matched, "matched sales");
      assert.equal(window.floor_max, past.floor);
      assert.equal(window.floor_known_secs, days * DAY, "known floor");
    });
    add(`listing window of ${days} days for a quiet item`, async () => {
      const window = await windowOf(days, 2);
      const { price } = cheapestOf(feed, [63], 2, false);
      assert.deepEqual(
        pick(window, ["additions", "removals", "undercuts", "floor_min", "floor_max", "floor_known_secs"]),
        { additions: 0, removals: 0, undercuts: 0, floor_min: price, floor_max: price, floor_known_secs: days * DAY });
      assert.equal(window.matches.sales_without_receipt, 0);
    });
  }
  add("floor_history shows the undercut and the recovery", async () => {
    const from = unix() - 3 * DAY;
    const { from: start, points } = await api.get(`/api/v1/floor_history/Gilgamesh/${past.item}?hq=nq&from=${from}`);
    assert.equal(start, from);
    const prices = points.map((point) => point.price);
    assert.deepEqual([prices[0], Math.min(...prices), prices.at(-1)], [past.floor, past.floor - 20, past.floor]);
  });
  add("undercut_pressure counts the undercut", async () => {
    const pressure = await api.get(`/api/v1/undercut_pressure/Gilgamesh/${past.item}?hq=nq&from=${unix() - 3 * DAY}`);
    assert.equal(pressure.buckets.reduce((total, { trims, cuts }) => total + trims + cuts, 0), 1);
    assert(pressure.coverage_from < unix() - 90 * DAY, `covered from ${pressure.coverage_from}`);
  });
  return checks;
}

// One token at a time: a comment, a whole script or style, a tag, or text.
const HTML = /(<!--[\s\S]*?--!?>|<!>)|<(script|style)\b[\s\S]*?<\/\2\b[^>]*>|<(?:"[^"]*"|'[^']*'|[^"'>])*>|([^<]+)/gi;

/** What a visitor can read on a page: no markup, scripts or streamed data. */
function visibleText(html) {
  let text = "";
  for (const [, comment, , words] of html.matchAll(HTML)) {
    // Leptos separates pieces of one sentence with comments, so those join up.
    if (!comment) text += words ?? " ";
  }
  return text.replace(/\s+/g, " ").trim();
}

/** Server-rendered pages, checked for the numbers they are there to show. */
function pageChecks({ page, status }, feed) {
  const money = (value) => value.toLocaleString("en-US");
  const [world] = WORLDS;
  const floor = (item, hq) =>
    Math.min(...select(feed.listings, { worlds: [world.id], item, hq }).map((row) => row.price));
  const shows = async (path, ...texts) => {
    const text = await page(path);
    for (const expected of texts) assert(text.includes(expected), `${path} does not show "${expected}"`);
  };
  // By time of sale, which is not always the order in which they arrived.
  const newest = () => select(feed.sales, { worlds: [world.id], item: 5057 })
    .reduce((a, b) => (a.soldAt > b.soldAt ? a : b));
  return [
    ["home page", () => shows("/", "Market movers")],
    ["item page", () => shows("/item/Gilgamesh/5057", "Iron Ingot", money(floor(5057, false)),
      money(floor(5057, true)), money(newest().price), newest().buyer)],
    ["item page for a region", () => shows("/item/North-America/5057", "Iron Ingot", money(floor(5057, false)))],
    ["item page for an unknown world", async () => {
      assert.equal(await status("/item/Nonsense/5057"), 404);
    }],
    ["trends page", () => shows("/trends/Gilgamesh", "Bronze Ingot", money(floor(5057, true)))],
    ["recipe page", () => shows("/recipe-analyzer/Gilgamesh", "Iron Ingot", money(floor(5057, false)))],
    ["flip finder page", () => shows("/flip-finder/Behemoth", "Flip Finder - Behemoth")],
    ["vendor resale page", () => shows("/vendor-resale/Gilgamesh", "Vendor Resale")],
    ["category page", () => shows("/items/category/Metal", "Metal")],
  ];
}

module.exports = { apiChecks, newHistoryChecks, oldHistoryChecks, pageChecks, visibleText };
