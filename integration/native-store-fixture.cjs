"use strict";

/**
 * A small synthetic market and the answers the site must give about it.
 *
 * Expected values are worked out here from the raw sales, never read back from
 * the server or its database, so a mistake shared by the store and its importer
 * still shows up. The market is the same on every run apart from its position
 * in time: every sale is an age relative to `now`.
 */

const HOUR = 3600;
const DAY = 24 * HOUR;

// Three scopes to tell apart: one world, a datacenter of two, a region of four.
// Cerberus is outside that region and must never leak into it.
const WORLDS = [
  { id: 63, name: "Gilgamesh", datacenter: "Aether", region: "North-America" },
  { id: 73, name: "Adamantoise", datacenter: "Aether", region: "North-America" },
  { id: 77, name: "Ultros", datacenter: "Primal", region: "North-America" },
  { id: 78, name: "Behemoth", datacenter: "Primal", region: "North-America" },
  { id: 80, name: "Cerberus", datacenter: "Chaos", region: "Europe" },
];

// Only 5057 trades enough gil to count as a mover across a region.
const ITEMS = [
  { id: 5057, qualities: [false, true], price: 21_000 },
  { id: 5056, qualities: [false, true], price: 640 },
  { id: 5106, qualities: [false], price: 87 },
  { id: 2, qualities: [false], price: 45 },
];

// Hours before `now`. Nothing sits within two hours of a 1, 2, 7, 30 or 90 day
// boundary, so the answers do not depend on when a refresh happens to run. The
// two oldest are outside every window and only visible in full history. More than
// two years apart, they always leave a calendar year without a single sale. A
// region's movers need three separate hours in each half of the last day.
const SALE_AGES = [
  0.6, 2, 5, 9, 14, 17, 20, 27, 33, 41, 53, 70, 95, 120, 150, 180, 220, 300, 400,
  520, 650, 760, 900, 1200, 1600, 2000, 2300, 2600, 9500, 28_000,
];

/** Small seeded generator (mulberry32), so a failure can be reproduced. */
function random(seed) {
  let state = seed >>> 0;
  return () => {
    state = (state + 0x6d2b79f5) >>> 0;
    let t = state;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

/** @returns {{sales: object[], listings: object[]}} */
function createMarket(now) {
  const next = random(20261223);
  const between = (low, high) => low + Math.floor(next() * (high - low + 1));
  const sales = [];
  const listings = [];
  // An item never sells twice in one second. The first and last price of a chart
  // bucket would otherwise depend on which sale PostgreSQL stored first.
  const taken = new Set();
  const moment = (item, age) => {
    let soldAt = Math.floor(now - age * HOUR) - between(0, 600);
    while (taken.has(`${item}:${soldAt}`)) soldAt -= 1;
    taken.add(`${item}:${soldAt}`);
    return soldAt;
  };
  for (const [worldIndex, world] of WORLDS.entries()) {
    for (const item of ITEMS) {
      for (const hq of item.qualities) {
        // Worlds differ by enough to make the cheapest one unambiguous.
        const base = item.price * (hq ? 3 : 1) * (1 + worldIndex * 0.15);
        for (const age of SALE_AGES) {
          sales.push({
            world: world.id,
            item: item.id,
            hq,
            price: Math.round(base * (0.9 + next() * 0.2)),
            quantity: between(1, 5),
            soldAt: moment(item.id, age),
            buyer: `Buyer ${between(1, 40)}`,
          });
        }
        for (let retainer = 0; retainer < 3; retainer++) {
          listings.push(listing(world, item.id, hq, {
            retainer,
            price: Math.round(base * (1.02 + retainer * 0.05)),
            quantity: between(1, 20),
            reviewedAt: Math.floor(now - (retainer + 1) * HOUR),
          }));
        }
      }
    }
  }
  return { sales, listings };
}

function listing(world, item, hq, { retainer, price, quantity, reviewedAt, tag = "" }) {
  return {
    id: `${world.id}-${item}-${hq ? "hq" : "nq"}-${retainer}${tag}`,
    world: world.id,
    item,
    hq,
    price,
    quantity,
    reviewedAt,
    retainer: `Seller${world.id}x${retainer}`,
    retainerId: String(world.id * 1000 + retainer),
  };
}

/**
 * What a worker observed about one item before the native store existed: a
 * listing that was repriced and withdrawn, and one that sold.
 *
 * @returns rows for the ClickHouse tables, and what each window must report
 */
function createPast(now, { sales, listings }) {
  const [world] = WORLDS;
  const item = 5106;
  const mine = { worlds: [world.id], item, hq: false };
  const [sale] = select(sales, { ...mine, from: now - 6 * HOUR, to: now - 5 * HOUR + 1 });
  const floor = Math.min(...select(listings, mine).map((row) => row.price));
  const [withdrawn, sold] = ["withdrawn", "sold"].map((name, index) => ({
    listing_id: `${world.id}-${item}-${name}`, pg_listing_id: 9_000_000 + index, retainer_id: 9_000 + index,
  }));
  const at = (time, kind, listing, price, quantity, previous) => ({
    event_time: time, kind, source: "websocket", item_id: item, hq: 0, world_id: world.id, ...listing,
    price_per_unit: price, quantity, prev_price: previous ?? 0, prev_quantity: previous ? quantity : 0,
    reviewed_at: time,
  });
  const events = [
    at(now - 30 * HOUR, "added", withdrawn, floor - 10, 9),
    at(now - 28 * HOUR, "updated", withdrawn, floor - 20, 9, floor - 10),
    at(now - 26 * HOUR, "removed", withdrawn, floor - 20, 9),
    at(sale.soldAt - HOUR, "added", sold, sale.price, sale.quantity),
    at(sale.soldAt + 30, "removed", sold, sale.price, sale.quantity),
  ];
  const floors = [floor - 10, floor - 20, floor, Math.min(floor, sale.price), floor]
    .map((price, index) => ({ price, time: events[index].event_time }))
    .filter(({ price }, index, all) => price !== (all[index - 1]?.price ?? floor));
  const lately = { additions: 1, removals: 1, undercuts: 0, new_listings: 1, matched: 1, floor_min: Math.min(floor, sale.price) };
  const all = { additions: 2, removals: 2, undercuts: 1, new_listings: 2, matched: 1, floor_min: floor - 20 };
  return {
    item, world, floor,
    listing_events: events,
    floor_changes: floors.map(({ price, time }) => ({
      event_time: time, item_id: item, hq: 0, world_id: world.id, price_per_unit: price, reason: "listing",
    })),
    windows: { 1: lately, 7: all, 30: all, 90: all },
  };
}

/**
 * The latest second, no later than `at`, in which an item has not sold yet.
 *
 * Live sales need one too, and it has to be in the past: a chart ends before the
 * current second, so a sale made right now only shows up in the next one.
 */
function freeSecond(sales, item, at) {
  const taken = new Set(sales.filter((sale) => sale.item === item).map((sale) => sale.soldAt));
  while (taken.has(at)) at -= 1;
  return at;
}

/** World IDs covered by a world, datacenter or region name. */
function scope(name) {
  const ids = WORLDS.filter(
    (world) => world.name === name || world.datacenter === name || world.region === name,
  ).map((world) => world.id);
  if (ids.length === 0) throw new Error(`unknown scope ${name}`);
  return ids;
}

function select(rows, { worlds, item, hq, from = 0, to = Infinity }) {
  return rows.filter(
    (row) =>
      worlds.includes(row.world) &&
      (item === undefined || row.item === item) &&
      (hq === undefined || row.hq === hq) &&
      (row.soldAt === undefined || (row.soldAt >= from && row.soldAt < to)),
  );
}

const sum = (rows, value) => rows.reduce((total, row) => total + value(row), 0);

// The server rounds halves to the nearest even number, as ClickHouse does.
function roundHalfEven(value) {
  const floor = Math.floor(value);
  if (value - floor !== 0.5) return Math.round(value);
  return floor % 2 === 0 ? floor : floor + 1;
}

/** Everything `/api/v1/sale_stats` reports for one item, quality and scope. */
function saleStats(sales) {
  const prices = sales.map((sale) => sale.price).sort((a, b) => a - b);
  const units = sum(sales, (sale) => sale.quantity);
  const gil = sum(sales, (sale) => sale.price * sale.quantity);
  return {
    min_price: prices[0],
    // The lower of the two middle prices, never their average.
    median_price: prices[Math.floor((prices.length - 1) / 2)],
    avg_price: roundHalfEven(sum(sales, (sale) => sale.price) / prices.length),
    num_sold: prices.length,
    last_sold_unix: Math.max(...sales.map((sale) => sale.soldAt)),
    units_sold: units,
    vwap: roundHalfEven(gil / units),
    gil_volume: gil,
  };
}

/** Sales grouped by time, oldest group first. */
function groupByTime(sales, width) {
  const groups = new Map();
  for (const sale of [...sales].sort((a, b) => a.soldAt - b.soldAt)) {
    const start = Math.floor(sale.soldAt / width) * width;
    if (!groups.has(start)) groups.set(start, []);
    groups.get(start).push(sale);
  }
  return groups;
}

/** The buckets of one `/api/v1/price_series` line. */
function chartBuckets(sales, width) {
  return [...groupByTime(sales, width)].map(([ts, group]) => {
    const prices = group.map((sale) => sale.price).sort((a, b) => a - b);
    // Unlike the statistics, charts take the upper of two middle prices.
    const quantile = (level) => prices[Math.floor(level * prices.length)];
    return {
      ts,
      open: group[0].price,
      high: prices.at(-1),
      low: prices[0],
      close: group.at(-1).price,
      gil: sum(group, (sale) => sale.price * sale.quantity),
      units: sum(group, (sale) => sale.quantity),
      sales: group.length,
      p25: quantile(0.25),
      p50: quantile(0.5),
      p75: quantile(0.75),
    };
  });
}

/** The cells of `/api/v1/price_density`, keyed by `time:bin`. */
function densityGrid(sales, width, bins) {
  const prices = sales.map((sale) => sale.price);
  const low = Math.min(...prices);
  const height = Math.max(1, (Math.max(...prices) - low + 1) / bins);
  const cells = {};
  for (const [ts, group] of groupByTime(sales, width)) {
    for (const { price } of group) {
      const cell = `${ts}:${Math.min(bins - 1, Math.floor((price - low) / height))}`;
      cells[cell] = (cells[cell] ?? 0) + 1;
    }
  }
  return { low, width: height, cells };
}

/** Volume-weighted prices of the hours that had sales, oldest first. */
function hourly(sales) {
  return [...groupByTime(sales, HOUR).values()].map((group) => {
    const units = sum(group, (sale) => sale.quantity);
    const gil = sum(group, (sale) => sale.price * sale.quantity);
    return { units, gil, vwap: Math.floor(gil / units) };
  });
}

/** The current-board half of `/api/v1/listing_stats`. */
function boardStats(listings) {
  return {
    alive_count: listings.length,
    alive_units: sum(listings, (row) => row.quantity),
    distinct_retainers: new Set(listings.map((row) => `${row.world}:${row.retainerId}`)).size,
    oldest_reviewed_unix: Math.min(...listings.map((row) => row.reviewedAt)),
    floor_alive: Math.min(...listings.map((row) => row.price)),
  };
}

/** Item and quality pairs with at least one row, in the server's order. */
function keys(rows) {
  return [...new Set(rows.map((row) => `${row.item}:${row.hq ? 1 : 0}`))]
    .map((key) => {
      const [item, hq] = key.split(":").map(Number);
      return { item, hq: hq === 1 };
    })
    .sort((a, b) => a.item - b.item || Number(a.hq) - Number(b.hq));
}

module.exports = {
  DAY,
  HOUR,
  ITEMS,
  WORLDS,
  boardStats,
  chartBuckets,
  createMarket,
  createPast,
  densityGrid,
  freeSecond,
  hourly,
  keys,
  listing,
  roundHalfEven,
  saleStats,
  scope,
  select,
};
