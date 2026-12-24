"use strict";

/**
 * Runs the whole site on the native store with no ClickHouse at all.
 *
 *   ./scripts/run_native_e2e.sh absent
 *
 * One market worker and two web replicas, in the production split, on a scratch
 * PostgreSQL and a stand-in market feed. The worker goes through the same steps
 * as the production rollout: ClickHouse only, capture, load history, certify,
 * stop ClickHouse, native. A tripwire listens where ClickHouse would be, so a
 * hidden call fails the test instead of being mistaken for an empty answer.
 *
 * See docs/native-store-e2e.md.
 */

const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const { apiChecks, newHistoryChecks, pageChecks } = require("./native-store-checks.cjs");
const market = require("./native-store-fixture.cjs");
const { check, complaints, get, log, main, repo, settings, through } = require("./native-store-harness.cjs");
const { sleep, startTripwire, waitFor } = require("./native-store-stack.cjs");

main("native", async (site) => {
  const { root, store, now, db, feed, webWire, worker, capture, native } = site;
  const workerWire = await startTripwire("worker");
  site.cleanup.push(workerWire.close);
  site.clickhouse = { CLICKHOUSE_URL: workerWire.url };

  // ---------------------------------------------------------------- ClickHouse
  log("step 1: ClickHouse only, history arrives through catch-up");
  let active = worker("worker-1-clickhouse");
  await active.healthy();
  const webs = site.webs();
  await Promise.all(webs.map((server) => server.healthy()));
  await site.landed([active]);
  await check("the tripwire notices a worker that uses ClickHouse", () =>
    waitFor("a ClickHouse call", () => workerWire.hits.length > 0, { alive: [active], timeout: 20_000 }));

  // ------------------------------------------------------------------- capture
  log("step 2: capture on, reads still on ClickHouse");
  await active.stop();
  active = worker("worker-2-capture", capture);
  await active.healthy();
  await site.subscribed([active]);
  site.trade();
  await site.landed([active]);
  await site.drained([active]);

  // The steps of the rollout plan. The slow ones run beside the worker.
  log("step 3: load and certify every year PostgreSQL holds");
  const years = await site.years();
  const thisYear = new Date().getUTCFullYear();
  const history = async (through) =>
    db.psql(await site.tool("history-sql", ["--from", String(years[0]), "--through", String(through)]));
  const built = path.join(root, "built");
  const copy = path.join(root, "copy");
  await check("closed years are built beside the worker and installed", async () => {
    fs.mkdirSync(built);
    await site.tool("import-history", ["--store-dir", built], await history(thisYear - 1));
    const output = await site.install(built, active);
    for (const year of years.filter((year) => year < thisYear)) assert.match(output, new RegExp(`\\b${year}\\b`));
  });
  await active.stop();
  // Production has capture on before the year begins and can skip this.
  await check(`the sales of ${thisYear} before capture are merged`, () => site.merge(thisYear));
  let frozen;
  await check("the stopped store is copied", async () => {
    await site.tool("copy-store", ["--store-dir", store, "--output", copy]);
    frozen = await history(thisYear);
  });
  active = worker("worker-3-capture", capture);
  await active.healthy();
  await site.subscribed([active]);
  feed.sell(site.liveSale(21_222));
  await site.landed([active]);
  await site.drained([active]);
  await check(`the copy matches PostgreSQL in ${years.join(", ")} and certifies the live store`, async () => {
    const output = await site.tool("certify-history", ["--store-dir", copy], frozen);
    for (const year of years) assert.match(output, new RegExp(`^OK ${year} \\| [1-9]\\d* sales match, 0 still queued$`, "m"));
    assert.match(await site.install(copy, active), new RegExp(`certified \\[${years.join(", ")}\\]`));
  });
  await active.stop();

  // ------------------------------------------------------------------- cutover
  log("step 4: stop ClickHouse");
  // There never was a ClickHouse to drain into, so its queue is dropped here.
  // The stop script still insists that it is empty.
  await db.psql("DELETE FROM clickhouse_sale_outbox;", "-v", "ON_ERROR_STOP=1");
  const early = worker("worker-refused-early", native);
  await check("native mode refuses to start before ClickHouse is stopped", async () => {
    const exit = await Promise.race([early.exited, sleep(60_000)]);
    assert(exit && exit.code !== 0, "the worker kept running");
    assert.match(early.log(), /ULTROS_CLICKHOUSE_WRITES disagrees/);
  });
  await early.kill();
  await site.retire();
  const lost = path.join(root, "wrong-volume");
  fs.mkdirSync(lost);
  const misplaced = worker("worker-refused-volume", { ...native, ULTROS_STORE_DIR: lost });
  await check("native mode refuses an empty volume in place of the real one", async () => {
    const exit = await Promise.race([misplaced.exited, sleep(60_000)]);
    assert(exit && exit.code !== 0, "the worker started without its data");
  });
  await misplaced.kill();
  workerWire.hits.length = 0;

  // -------------------------------------------------------------------- native
  log("step 5: native only");
  active = worker("worker-4-native", native);
  await active.healthy();
  await site.refreshed([active, ...webs], webs[0]);

  log("step 6: every endpoint and page, on both replicas");
  const replicas = webs.map((server) => [server.name, through(server)]);
  const everything = (api) => [...apiChecks(api, feed), ...newHistoryChecks(api, feed)];
  for (const [name, api] of replicas) {
    for (const [title, test] of everything(api)) await check(`${name}: ${title}`, test);
    for (const [title, test] of pageChecks(api.page, feed)) await check(`${name}: ${title}`, test);
  }

  // ---------------------------------------------------------------------- live
  log("step 7: a live sale and a live listing reach both replicas");
  // Charts are cached, so each look asks for a slightly different window.
  let nudge = 0;
  const chart = async (api) => {
    const from = now - 6 * market.DAY - ++nudge;
    const { series } = await api.get(`/api/v1/price_series/Gilgamesh/5057?from=${from}`);
    return series[0].buckets.reduce((total, bucket) => total + bucket.sales, 0);
  };
  const before = await Promise.all(replicas.map(([, api]) => chart(api)));
  feed.sell(site.liveSale(22_222));
  feed.list(site.liveListing(19_005, { retainer: 2, tag: "-cheaper" }));
  await site.landed([active]);
  await site.drained([active]);
  await check("the chart gains exactly one sale", async () => {
    const after = await Promise.all(replicas.map(([, api]) => chart(api)));
    assert.deepEqual(after, before.map((count) => count + 1));
  });
  await check("the new floor is recorded", () =>
    waitFor("the floor to change", async () => {
      for (const [, api] of replicas) {
        const { points } = await api.get(`/api/v1/floor_history/Gilgamesh/5057?hq=nq&from=${++nudge}`);
        assert.equal(points.at(-1).price, 19_005);
      }
      return true;
    }, { alive: [active], timeout: 15_000 }));

  await check("every metric on the native store dashboard exists", async () => {
    const dashboard = fs.readFileSync(path.join(repo, "docs/grafana-native-store-dashboard.json"), "utf8");
    const metrics = await get(site.metricsUrl);
    const names = new Set(dashboard.match(/ultros_native_[a-z_]+/g));
    // Counters appear with their first event, and nothing has gone wrong here.
    const missing = [...names].filter((name) => !name.endsWith("_failures_total") && !metrics.includes(name));
    assert.deepEqual(missing, []);
  });

  // ------------------------------------------------------------------ takeover
  log("step 8: the worker is killed while a replacement waits");
  const standby = worker("worker-5-standby", native);
  await waitFor("the replacement to queue for the lease", () => /waiting in standby/.test(standby.log()),
    { alive: [active, standby] });
  const complaintsBefore = [active, ...webs].map((server) => [server.name, complaints(server.log())]);
  for (let index = 0; index < 40; index++) {
    feed.sell(site.liveSale(20_500 + index, `Burst ${index}`));
  }
  // The moment PostgreSQL has them, before the store has settled its queue.
  await site.landed([active], { interval: 10 });
  await active.kill();
  log(`  killed with ${(await site.queues()).sales} of 40 sales not yet acknowledged`);
  await standby.healthy();
  await site.drained([standby]);
  await waitFor("both replicas to reach the new worker", async () => {
    for (const [, api] of replicas) assert.equal(await api.status("/api/v1/market_pulse/Aether"), 200);
    return true;
  }, { alive: [standby, ...webs] });
  await check("no sale is lost or counted twice", async () => {
    const after = await Promise.all(replicas.map(([, api]) => chart(api)));
    assert.deepEqual(after, before.map((count) => count + 41));
  });
  await check("nothing is quarantined", async () => assert.equal((await site.queues()).quarantined, 0));
  // Statistics keep their refresh time across a restart, so they rightly do
  // not include the last minute. Everything else is live.
  const refreshed = /^(sale_stats|item_stats|resale_quality|trends|best_deals)/;
  await waitFor("the board to be refreshed", async () =>
    (await replicas[0][1].status("/api/v1/listing_stats/Gilgamesh")) === 200, { alive: [standby] });
  for (const [title, test] of everything(replicas[0][1])) {
    if (!refreshed.test(title)) await check(`after the takeover: ${title}`, test);
  }

  if (settings.keep) {
    log(`web: ${webs.map((server) => server.url).join(" ")} worker: ${standby.url} db: ${db.url}`);
    return;
  }

  // ------------------------------------------------------------------ evidence
  log("step 9: shut down and compare what is left");
  await check("everything stops cleanly", async () => {
    await Promise.all(webs.map((server) => server.stop()));
    await standby.stop();
  });
  await check("the store still matches PostgreSQL row for row", () => site.reconcile(years));
  await check("the native workers never called ClickHouse", () => assert.deepEqual(workerWire.hits, []));
  await check("the web replicas never called ClickHouse", () => assert.deepEqual(webWire.hits, []));
  for (const [name, lines] of [...complaintsBefore, [standby.name, complaints(standby.log())]]) {
    await check(`${name} logged no errors`, () => assert.deepEqual(lines, []));
  }
});
