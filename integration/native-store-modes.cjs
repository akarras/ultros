"use strict";

/**
 * Runs the site through every mode of the rollout beside a real ClickHouse.
 *
 *   ./scripts/run_native_e2e.sh modes
 *
 * The same questions with the same expected answers go to each mode:
 *
 *   clickhouse  what production runs today, the reference
 *   shadow      ClickHouse answers, every answer is also computed natively
 *   native      the store answers, ClickHouse still receives every write
 *   retired     ClickHouse is stopped
 *   clickhouse  back again, with what it missed replayed into it
 *
 * The first run is aged by 100 days, so that listing windows, floors and
 * receipts have a history that only ClickHouse knows and that must be imported.
 *
 * See docs/native-store-e2e.md.
 */

const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const { apiChecks, oldHistoryChecks, pageChecks } = require("./native-store-checks.cjs");
const market = require("./native-store-fixture.cjs");
const { check, complaints, get, log, main, repo, settings, through } = require("./native-store-harness.cjs");
const { run, startClickhouse, waitFor, windows } = require("./native-store-stack.cjs");

const python = process.env.PYTHON ?? (windows ? "python" : "python3");
/** Outcomes of a shadow comparison that say nothing about the values. */
const HARMLESS = new Set(["match", "within_quantile_tolerance", "busy"]);
/** Differences by design. Section 4 of the runbook has the reasons. */
const EXPLAINED = {
  // ClickHouse mixes the prices of both qualities into one change.
  category_heat: ["value_mismatch"],
  // Each side picks its own moment, so a pair with one cutoff is rare. Both are
  // checked against the fixture instead. The first request only orders one.
  listing_snapshot: ["cutoff_mismatch", "native_error"],
};

/** Make the first run of the worker look like it happened 100 days ago. */
async function age(clickhouse, past) {
  for (const [table, column] of [
    ["listing_events", "event_time"], ["floor_changes", "event_time"], ["_listing_events_seed", "seeded_at"],
  ]) {
    await clickhouse.query(`CREATE TABLE aged AS ${table}`);
    await clickhouse.query(
      `INSERT INTO aged SELECT * REPLACE(${column} - INTERVAL 100 DAY AS ${column}) FROM ${table}`);
    await clickhouse.query(`EXCHANGE TABLES aged AND ${table}`);
    await clickhouse.query("DROP TABLE aged SYNC");
  }
  // On an empty server the analyzer can be quicker than the schema. It then
  // leaves its anchor to the next start, so these do not depend on it.
  await clickhouse.query("TRUNCATE TABLE floor_anchors");
  await clickhouse.query(
    `INSERT INTO floor_anchors SELECT now() - INTERVAL 100 DAY, arrayJoin([${market.WORLDS.map(({ id }) => id)}])`);
  // Catch-up has no receipts. A worker that was running would have had them.
  await clickhouse.query(
    `INSERT INTO sale_receipts SELECT pg_id, sold_date + 20, sold_date, item_id, hq, world_id, price_per_item, quantity
     FROM sales FINAL WHERE sold_date > now() - INTERVAL 99 DAY`);
  for (const table of ["listing_events", "floor_changes"]) {
    await clickhouse.query(
      `INSERT INTO ${table} FORMAT JSONEachRow\n${past[table].map((row) => JSON.stringify(row)).join("\n")}`);
  }
}

/** `{query: {status: count}}` of everything shadow mode has compared. */
function comparisons(metrics) {
  const found = {};
  for (const [, labels, count] of metrics.matchAll(/^ultros_analytics_shadow_diff_total\{([^}]*)\} (\S+)$/gm)) {
    const { query, status } = Object.fromEntries([...labels.matchAll(/(\w+)="([^"]*)"/g)].map(([, k, v]) => [k, v]));
    (found[query] ??= {})[status] = Number(count);
  }
  return found;
}

main("modes", async (site) => {
  const { root, cleanup, store, now, db, feed, webWire, worker, capture, native } = site;
  log("starting ClickHouse");
  const clickhouse = await startClickhouse({
    image: settings.clickhouse, name: `ultros-modes-e2e-ch-${process.pid}`, bin: settings.clickhouseBin, dir: root,
  });
  cleanup.push(clickhouse.remove);
  site.clickhouse = clickhouse.env;
  const past = market.createPast(now, feed);
  const workers = [];
  let active;
  /** Start the next worker. Returns when that was, in seconds. */
  const start = async (name, env) => {
    const since = Math.floor(Date.now() / 1000);
    active = worker(`worker-${workers.length + 1}-${name}`, env);
    workers.push(active);
    await active.healthy();
    return since;
  };

  /** ClickHouse has every sale, and nothing waits for it. */
  const mirrored = () =>
    waitFor("ClickHouse to have every sale", async () => {
      assert.equal((await site.queues()).clickhouse, 0);
      assert.equal(await clickhouse.count("SELECT count() FROM sales FINAL"), feed.sales.length);
      return true;
    }, { alive: [active], timeout: 90_000 });

  /** A new worker rebuilds the statistics and answers from the old ones until it is done. */
  const rebuilt = async (since) => {
    const tables = ["sale_stats_window", "item_stats_window", "sales_hourly", "world_kpi_5min", "listing_alive"];
    await waitFor("ClickHouse to rebuild its statistics", async () => {
      for (const table of tables) {
        const key = table.endsWith("_window") ? "world_id, window_days" : "world_id";
        const oldest = await clickhouse.count(
          `SELECT toUnixTimestamp(min(at)) FROM (SELECT max(computed_at) AS at FROM ${table} GROUP BY ${key})`);
        assert(oldest >= since, `${table} is ${since - oldest} seconds behind`);
      }
      return true;
    }, { alive: [active], timeout: 120_000, interval: 1_000 });
  };

  const observed = (label, sql, expected) =>
    waitFor(`ClickHouse to have ${label}`, async () => {
      assert.equal(await clickhouse.count(sql), expected);
      return true;
    }, { alive: [active], timeout: 60_000 });

  // ---------------------------------------------------------------- the past
  log("step 1: ClickHouse only, history arrives through catch-up and is aged by 100 days");
  await start("clickhouse", {});
  const webs = site.webs();
  await Promise.all(webs.map((server) => server.healthy()));
  await site.landed([active]);
  await mirrored();
  await waitFor("every listing and floor to be observed", async () => {
    const [listings, floors] = await Promise.all([
      clickhouse.count("SELECT uniqExact(pg_listing_id) FROM listing_events"),
      clickhouse.count("SELECT uniqExact(item_id, hq, world_id) FROM floor_changes"),
    ]);
    assert.deepEqual([listings, floors],
      [feed.listings.length, market.WORLDS.length * market.keys(feed.listings).length]);
    return true;
  }, { alive: [active], timeout: 90_000 });
  await active.stop();
  await age(clickhouse, past);

  const replicas = webs.map((server) => [server.name, through(server)]);
  /** Ask everything. Pages come from the same data, so one replica will do. */
  const ask = async (mode, { skip, ...backend } = {}) => {
    await site.refreshed([active, ...webs], webs[0]);
    const [[, api]] = replicas;
    await waitFor("the listing windows to be built", async () => {
      const answers = await Promise.all([1, 7, 30, 90].map((days) =>
        api.status(`/api/v1/listing_stats/Gilgamesh?window=${days}`)));
      return answers.every((status) => status === 200);
    }, { alive: [active, ...webs], timeout: 120_000, interval: 1_000 });
    const checks = [
      ...apiChecks(api, feed, backend),
      ...oldHistoryChecks(api, feed, past),
      ...pageChecks(api.page, feed),
    ];
    for (const [title, test] of checks) {
      if (!skip?.test(title)) await check(`${mode}: ${title}`, test);
    }
  };

  // --------------------------------------------------------------- reference
  log("step 2: the reference, ClickHouse answers");
  // The first of these two runs builds the statistics from the aged history.
  await start("clickhouse", {});
  await site.subscribed([active]);
  site.trade();
  await site.landed([active]);
  await mirrored();
  await active.stop();
  await rebuilt(await start("clickhouse", {}));
  await ask("clickhouse", { rounded: true });

  // ----------------------------------------------------------------- history
  log("step 3: capture on, then history is loaded from both databases");
  await active.stop();
  await start("capture", capture);
  await site.subscribed([active]);
  feed.sell(site.liveSale(21_222));
  feed.list(site.liveListing(20_015, { retainer: 3, tag: "-capture" }));
  await site.landed([active]);
  await site.drained([active]);
  await mirrored();
  await observed("the live listing", "SELECT count() FROM listing_events WHERE price_per_unit = 20015", 1);
  await observed("the live sale", "SELECT count() FROM sale_receipts WHERE price_per_unit = 21222", 1);
  const exported = path.join(root, "exported");
  const built = path.join(root, "built");
  await check("event history is exported from ClickHouse and installed", async () => {
    await run(python, [
      path.join(repo, "scripts/export_market_history.py"), "--output", exported,
      "--end", String(Math.floor(Date.now() / 1000)),
      "--client", ...clickhouse.client, "--database", clickhouse.database,
    ]);
    await site.tool("import-events", ["--store-dir", built, "--input", exported]);
    await site.install(built, active);
  });
  await active.stop();
  const years = await site.years();
  await check(`the sales of ${years.join(", ")} are loaded and match PostgreSQL`, async () => {
    for (const year of years) await site.merge(year);
    await site.reconcile(years);
  });

  // ------------------------------------------------------------------ shadow
  log("step 4: shadow, ClickHouse answers and the store is compared");
  await rebuilt(await start("shadow",
    { ...capture, ULTROS_ANALYTICS_BACKEND: "shadow", ULTROS_ANALYTICS_SHADOW_PER_MILLE: "1000" }));
  await waitFor("the native statistics to be built", async () => {
    const metrics = await get(site.metricsUrl);
    const ages = [...metrics.matchAll(/^ultros_native_window_age_seconds\{[^}]*\} (\S+)$/gm)];
    return ages.length === 4 && ages.every(([, age]) => Number(age) >= 0);
  }, { alive: [active], timeout: 180_000, interval: 1_000 });
  await ask("shadow", { rounded: true });
  await check("shadow: no difference is unexplained", async () => {
    const compared = comparisons(await get(site.metricsUrl));
    const unexplained = [];
    for (const [query, statuses] of Object.entries(compared)) {
      for (const [status, count] of Object.entries(statuses)) {
        if (!HARMLESS.has(status) && !EXPLAINED[query]?.includes(status)) unexplained.push(`${query} ${status} ${count}`);
      }
      if (!EXPLAINED[query] && !statuses.match && !statuses.within_quantile_tolerance) unexplained.push(`${query} never matched`);
    }
    assert.deepEqual(unexplained, []);
    log(`          compared: ${Object.keys(compared).sort().join(", ")}`);
  });

  // ------------------------------------------------------------------ native
  log("step 5: the store answers, ClickHouse still receives every write");
  await active.stop();
  await start("native", { ...capture, ULTROS_ANALYTICS_BACKEND: "native" });
  await site.subscribed([active]);
  await site.boarded(active);
  await ask("native");
  feed.sell(site.liveSale(21_333));
  feed.list(site.liveListing(20_025, { retainer: 4, tag: "-native" }));
  await site.landed([active]);
  await site.drained([active]);
  await check("ClickHouse still receives every write", async () => {
    await mirrored();
    await observed("the live listing", "SELECT count() FROM listing_events WHERE price_per_unit = 20025", 1);
    await observed("the live sale", "SELECT count() FROM sale_receipts WHERE price_per_unit = 21333", 1);
  });

  // ----------------------------------------------------------------- retired
  log("step 6: ClickHouse is stopped");
  await active.stop();
  await site.retire();
  await clickhouse.stop();
  await start("retired", native);
  await site.subscribed([active]);
  for (const price of [21_401, 21_402, 21_403]) feed.sell(site.liveSale(price));
  feed.list(site.liveListing(20_035, { retainer: 5, tag: "-retired" }));
  await site.landed([active]);
  await site.drained([active]);
  await active.stop();
  await start("retired", native);
  await site.boarded(active);
  // Statistics keep their refresh time across a restart, so they rightly do not
  // have the last sales. Everything else is live.
  await ask("retired", { skip: /^(sale_stats|item_stats|resale_quality|trends|best_deals)/ });

  // ---------------------------------------------------------------- and back
  log("step 7: back to ClickHouse, with what it missed");
  await active.stop();
  const delta = path.join(root, "delta");
  await check("the missed deliveries are replayed", async () => {
    const boundary = path.join(root, "boundary.json");
    fs.writeFileSync(boundary, await db.psql(site.script("analytics-delta-boundary.sql"), "-tA"));
    await site.tool("export-delta", ["--store-dir", store, "--boundary", boundary, "--output", delta]);
    await clickhouse.start();
    await run(python, [
      path.join(repo, "scripts/replay_market_delta.py"), "--input", delta,
      "--restore-database", clickhouse.database, "--verifier", settings.importer,
      "--client", ...clickhouse.client,
    ]);
    await db.psqlIn(delta, site.script("analytics-restore-clickhouse.sql"));
  });
  await start("clickhouse", capture);
  await check("ClickHouse has every sale and observation once", async () => {
    await mirrored();
    await observed("the listing it missed", "SELECT count() FROM listing_events WHERE price_per_unit = 20035", 1);
    await observed("the sales it missed", "SELECT count() FROM sale_receipts WHERE price_per_unit BETWEEN 21401 AND 21403", 3);
  });
  await active.stop();
  await rebuilt(await start("clickhouse", capture));
  await ask("clickhouse again", { rounded: true });

  if (settings.keep) {
    log(`web: ${webs.map((server) => server.url).join(" ")} worker: ${active.url} db: ${db.url}`);
    return;
  }

  // ---------------------------------------------------------------- evidence
  log("step 8: shut down and compare what is left");
  await site.drained([active]);
  await check("everything stops cleanly", async () => {
    await Promise.all(webs.map((server) => server.stop()));
    await active.stop();
  });
  await check("the store still matches PostgreSQL row for row", () => site.reconcile(years));
  await check("nothing is quarantined", async () => assert.equal((await site.queues()).quarantined, 0));
  await check("the web replicas never called ClickHouse", () => assert.deepEqual(webWire.hits, []));
  for (const server of [...workers, ...webs]) {
    await check(`${server.name} logged no errors`, () => assert.deepEqual(complaints(server.log()), []));
  }
});
