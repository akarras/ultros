"use strict";

/**
 * Runs the whole site on the native store with no ClickHouse at all.
 *
 *   ./scripts/run_native_e2e.sh
 *
 * One market worker and two web replicas, in the production split, on a scratch
 * PostgreSQL and a stand-in market feed. The worker goes through the same steps
 * as the production rollout: ClickHouse only, capture, load history, certify,
 * stop ClickHouse, native. A tripwire listens where ClickHouse would be, so a
 * hidden call fails the test instead of being mistaken for an empty answer.
 *
 * Needs Docker for PostgreSQL, or POSTGRES_BIN. See docs/native-store-e2e.md.
 */

const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const { apiChecks, pageChecks, visibleText } = require("./native-store-checks.cjs");
const market = require("./native-store-fixture.cjs");
const {
  Server, freePorts, run, sleep, startPostgres, startTripwire, waitFor, windows,
} = require("./native-store-stack.cjs");
const { startStandIn } = require("./universalis-stand-in.cjs");

const repo = path.resolve(__dirname, "..");
const exe = windows ? ".exe" : "";
const settings = {
  server: path.resolve(process.env.ULTROS_BIN ?? path.join(repo, `target/debug/ultros${exe}`)),
  importer: path.resolve(process.env.IMPORT_BIN ?? path.join(repo, `target/debug/ultros-store-import${exe}`)),
  site: path.resolve(process.env.SITE_DIR ?? path.join(repo, "target/site")),
  postgres: process.env.POSTGRES_IMAGE ?? "postgres:17-alpine",
  postgresBin: process.env.POSTGRES_BIN,
  // Leave everything running at the end, to look around or point a browser at.
  keep: process.env.KEEP === "1",
};

const started = Date.now();
const elapsed = () => `${((Date.now() - started) / 1000).toFixed(1)}s`.padStart(7);
const log = (message) => console.log(`${elapsed()}  ${message}`);

let passed = 0;
const failures = [];
/** Record one expectation and carry on, so a run reports everything wrong. */
async function check(name, test) {
  try {
    await test();
    passed += 1;
    log(`  ok    ${name}`);
  } catch (error) {
    failures.push({ name, error });
    log(`  FAIL  ${name}\n${String(error.message).replace(/^/gm, "          ")}`);
  }
}

async function request(url, body) {
  const response = await fetch(url, {
    signal: AbortSignal.timeout(30_000),
    ...(body && {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(body),
    }),
  });
  return { status: response.status, text: await response.text() };
}

async function get(url, body) {
  const { status, text } = await request(url, body);
  assert.equal(status, 200, `${url} answered ${status}: ${text.slice(0, 300)}`);
  return text;
}

/** The site as seen through one web replica. */
const through = (server) => ({
  get: async (path) => JSON.parse(await get(server.url + path)),
  post: async (path, body) => JSON.parse(await get(server.url + path, body)),
  status: async (path) => (await request(server.url + path)).status,
  page: async (path) => visibleText(await get(server.url + path)),
});

/** Lines a healthy run has no reason to log. */
function complaints(log) {
  return log.split("\n").filter((line) =>
    /\bERROR\b|panicked at/.test(line) &&
    // An answer that is not available yet. The endpoint checks judge those.
    !line.includes("query failed (unavailable)"));
}

async function main() {
  for (const file of [settings.server, settings.importer]) {
    assert(fs.existsSync(file), `${file} is missing. Run scripts/run_native_e2e.sh to build it.`);
  }
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "ultros-native-e2e-"));
  const cleanup = [];
  let interrupted = false;
  const interrupt = new Promise((resolve) => process.once("SIGINT", resolve)).then(() => (interrupted = true));
  let finished = false;
  try {
    await Promise.race([runStack({ root, cleanup }).then(() => (finished = true)), interrupt]);
  } finally {
    if (settings.keep && !interrupted) {
      log(`KEEP=1, everything is still running under ${root}. Ctrl+C stops it.`);
      await interrupt;
    }
    for (const stop of cleanup.reverse()) await stop().catch((error) => log(`cleanup: ${error.message}`));
    if (finished && failures.length === 0) fs.rmSync(root, { recursive: true, force: true, maxRetries: 5 });
    else log(`logs and store kept in ${root}`);
  }
  if (!finished) throw new Error("interrupted");
}

async function runStack({ root, cleanup }) {
  const now = Math.floor(Date.now() / 1000);
  const fixture = market.createMarket(now);
  const logDir = path.join(root, "logs");
  const app = path.join(root, "app");
  const store = path.join(root, "store");
  for (const dir of [logDir, app, store]) fs.mkdirSync(dir);
  // The same layout as the production image: the binary runs beside Cargo.toml
  // and a relative site directory.
  fs.copyFileSync(path.join(repo, "Cargo.toml"), path.join(app, "Cargo.toml"));
  if (fs.existsSync(settings.site)) fs.symlinkSync(settings.site, path.join(app, "site"), "junction");

  log("starting PostgreSQL, the stand-in feed and the ClickHouse tripwires");
  const [db, feed, workerWire, webWire, ports] = await Promise.all([
    startPostgres({
      image: settings.postgres,
      name: `ultros-native-e2e-${process.pid}`,
      bin: settings.postgresBin,
      dir: root,
    }),
    startStandIn({ worlds: market.WORLDS, market: fixture }),
    startTripwire("worker"),
    startTripwire("web"),
    freePorts(6),
  ]);
  cleanup.push(db.stop, feed.close, workerWire.close, webWire.close);

  const common = {
    DATABASE_URL: db.url,
    UNIVERSALIS_URL: feed.url,
    ULTROS_MARKET_TOKEN: "native-e2e-only",
    POSTGRES_MAX_CONNECTIONS: "15",
    POSTGRES_MIN_CONNECTIONS: "1",
    LEPTOS_SITE_ROOT: "site",
    LEPTOS_OUTPUT_NAME: "ultros",
    RUST_LOG: "warn,ultros=info",
  };
  const launch = (name, env) => {
    const server = new Server({ name, bin: settings.server, cwd: app, env: { ...common, ...env }, logDir });
    cleanup.push(() => server.kill());
    return server;
  };
  // A replacement worker waits for the lease before it binds, so both can use
  // one address, like two containers behind one service name.
  const worker = (name, env = {}) =>
    launch(name, {
      ULTROS_ROLES: "ingest,market",
      PORT: String(ports[0]),
      METRICS_PORT: String(ports[1]),
      CLICKHOUSE_URL: workerWire.url,
      // The stand-in has no 16,000-item board to sweep. Catch-up stays on.
      ULTROS_DISABLE_AUTOMATIC_RECONCILIATION: "true",
      ...env,
    });
  const web = (name, port, metricsPort) =>
    launch(name, {
      ULTROS_ROLES: "web",
      PORT: String(port),
      METRICS_PORT: String(metricsPort),
      HOSTNAME: `http://127.0.0.1:${port}`,
      ULTROS_MARKET_URL: `http://127.0.0.1:${ports[0]}`,
      ULTROS_SKIP_MIGRATIONS: "true",
      CLICKHOUSE_URL: webWire.url,
      DISCORD_CLIENT_ID: "0",
      DISCORD_CLIENT_SECRET: "unused",
      KEY: "native-e2e-cookie-key-".repeat(4),
    });
  const capture = { ULTROS_NATIVE_INGEST: "on", ULTROS_STORE_DIR: store };
  const native = { ...capture, ULTROS_ANALYTICS_BACKEND: "native", ULTROS_CLICKHOUSE_WRITES: "off" };

  const stored = async () => {
    const [[sales, listings]] = await db.rows(
      "SELECT (SELECT count(*) FROM sale_history), (SELECT count(*) FROM active_listing)");
    return { sales: Number(sales), listings: Number(listings) };
  };
  const queues = async () => {
    const [[sales, events, quarantined]] = await db.rows(
      `SELECT (SELECT count(*) FROM native_sale_outbox), (SELECT count(*) FROM native_market_outbox),
              (SELECT count(*) FROM native_sale_outbox WHERE quarantined_reason IS NOT NULL)
            + (SELECT count(*) FROM native_market_outbox WHERE quarantined_reason IS NOT NULL)`);
    return { sales: Number(sales), events: Number(events), quarantined: Number(quarantined) };
  };
  const landed = (alive, options) =>
    waitFor("PostgreSQL to match the feed", async () => {
      assert.deepEqual(await stored(), { sales: feed.sales.length, listings: feed.listings.length });
      return true;
    }, { alive, ...options });
  const drained = (alive) =>
    waitFor("the native queues to drain", async () => {
      const { sales, events } = await queues();
      return sales + events === 0;
    }, { alive });

  // ---------------------------------------------------------------- ClickHouse
  log("step 1: ClickHouse only, history arrives through catch-up");
  let active = worker("worker-1-clickhouse");
  await active.healthy();
  const webs = [web("web-a", ports[2], ports[3]), web("web-b", ports[4], ports[5])];
  await Promise.all(webs.map((server) => server.healthy()));
  await landed([active]);
  await check("the tripwire notices a worker that uses ClickHouse", () =>
    waitFor("a ClickHouse call", () => workerWire.hits.length > 0, { alive: [active], timeout: 20_000 }));

  // ------------------------------------------------------------------- capture
  log("step 2: capture on, reads still on ClickHouse");
  await active.stop();
  active = worker("worker-2-capture", capture);
  await active.healthy();
  await waitFor("the live socket", () => feed.subscribed("sales/add", "listings/add", "listings/remove"),
    { alive: [active] });
  const [gilgamesh] = market.WORLDS;
  const liveSale = (price, buyer = "Live Buyer") => ({
    world: gilgamesh.id, item: 5057, hq: false, price, quantity: 2, buyer,
    soldAt: market.freeSecond(feed.sales, 5057, Math.floor(Date.now() / 1000) - 2),
  });
  feed.sell(liveSale(21_111));
  const sold = feed.listings.find((row) => row.world === gilgamesh.id && row.item === 5057 && !row.hq);
  feed.unlist(sold);
  feed.list(market.listing(gilgamesh, 5057, false, {
    retainer: 1, price: 20_005, quantity: 3, reviewedAt: Math.floor(Date.now() / 1000), tag: "-live",
  }));
  await landed([active]);
  await drained([active]);

  // The steps of the rollout plan. The slow ones run beside the worker.
  log("step 3: load and certify every year PostgreSQL holds");
  const tool = (command, args, input) => run(settings.importer, [command, ...args], { input });
  const years = (await db.rows(
    "SELECT DISTINCT extract(year FROM sold_date)::int FROM sale_history ORDER BY 1")).map(([year]) => Number(year));
  const thisYear = new Date().getUTCFullYear();
  const history = async (through) =>
    db.psql(await tool("history-sql", ["--from", String(years[0]), "--through", String(through)]));
  const built = path.join(root, "built");
  const copy = path.join(root, "copy");
  /** Start the installation, let it check its files, then stop the worker for it. */
  const install = async (from) => {
    const installing = tool("install", ["--input", from, "--store-dir", store]);
    const [output] = await Promise.all([installing, sleep(1_000).then(() => active.stop())]);
    return output;
  };
  await check("closed years are built beside the worker and installed", async () => {
    fs.mkdirSync(built);
    await tool("import-history", ["--store-dir", built], await history(thisYear - 1));
    const output = await install(built);
    for (const year of years.filter((year) => year < thisYear)) assert.match(output, new RegExp(`\\b${year}\\b`));
  });
  await active.stop();
  // Production has capture on before the year begins and can skip this.
  await check(`the sales of ${thisYear} before capture are merged`, async () => {
    const rows = await db.psql(await tool("postgres-live-sql", ["--year", String(thisYear)]));
    await tool("merge-snapshot", ["--store-dir", store, "--year", String(thisYear)], rows);
  });
  let frozen;
  await check("the stopped store is copied", async () => {
    await tool("copy-store", ["--store-dir", store, "--output", copy]);
    frozen = await history(thisYear);
  });
  active = worker("worker-3-capture", capture);
  await active.healthy();
  feed.sell(liveSale(21_222));
  await landed([active]);
  await drained([active]);
  await check(`the copy matches PostgreSQL in ${years.join(", ")} and certifies the live store`, async () => {
    const output = await tool("certify-history", ["--store-dir", copy], frozen);
    for (const year of years) assert.match(output, new RegExp(`^OK ${year} \\| [1-9]\\d* sales match, 0 still queued$`, "m"));
    assert.match(await install(copy), new RegExp(`certified \\[${years.join(", ")}\\]`));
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
  const storeId = fs.readFileSync(path.join(store, "native-sale-store-id"), "utf8").trim();
  await db.psql(
    fs.readFileSync(path.join(repo, "scripts/analytics-stop-clickhouse.sql"), "utf8"),
    "-v", `store_id=${storeId}`,
  );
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
  await waitFor("the sale statistics to be built", async () => {
    const responses = await Promise.all([1, 7, 30, 90].map((days) =>
      fetch(`${webs[0].url}/api/v1/sale_stats/Gilgamesh?window=${days}`)));
    await Promise.all(responses.map((response) => response.text()));
    return responses.every((response) => response.ok);
  }, { alive: [active, ...webs], timeout: 120_000, interval: 1_000 });

  log("step 6: every endpoint and page, on both replicas");
  const replicas = webs.map((server) => [server.name, through(server)]);
  for (const [name, api] of replicas) {
    for (const [title, test] of apiChecks(api, feed)) await check(`${name}: ${title}`, test);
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
  feed.sell(liveSale(22_222));
  feed.list(market.listing(gilgamesh, 5057, false, {
    retainer: 2, price: 19_005, quantity: 1, reviewedAt: Math.floor(Date.now() / 1000), tag: "-cheaper",
  }));
  await landed([active]);
  await drained([active]);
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
    const metrics = await get(`http://127.0.0.1:${ports[1]}/metrics`);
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
    feed.sell(liveSale(20_500 + index, `Burst ${index}`));
  }
  // The moment PostgreSQL has them, before the store has settled its queue.
  await landed([active], { interval: 10 });
  await active.kill();
  log(`  killed with ${(await queues()).sales} of 40 sales not yet acknowledged`);
  await standby.healthy();
  await drained([standby]);
  await waitFor("both replicas to reach the new worker", async () => {
    for (const [, api] of replicas) assert.equal(await api.status("/api/v1/market_pulse/Aether"), 200);
    return true;
  }, { alive: [standby, ...webs] });
  await check("no sale is lost or counted twice", async () => {
    const after = await Promise.all(replicas.map(([, api]) => chart(api)));
    assert.deepEqual(after, before.map((count) => count + 41));
  });
  await check("nothing is quarantined", async () => assert.equal((await queues()).quarantined, 0));
  // Statistics keep their refresh time across a restart, so they rightly do
  // not include the last minute. Everything else is live.
  const refreshed = /^(sale_stats|item_stats|resale_quality|trends|best_deals)/;
  await waitFor("the board to be refreshed", async () =>
    (await replicas[0][1].status("/api/v1/listing_stats/Gilgamesh")) === 200, { alive: [standby] });
  for (const [title, test] of apiChecks(replicas[0][1], feed)) {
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
  await check("the store still matches PostgreSQL row for row", async () => {
    for (const year of years) {
      const rows = await db.psql(await tool("snapshot-sql", ["--year", String(year)]));
      await tool("reconcile-snapshot", ["--store-dir", store, "--year", String(year)], rows);
    }
  });
  await check("the native workers never called ClickHouse", () => assert.deepEqual(workerWire.hits, []));
  await check("the web replicas never called ClickHouse", () => assert.deepEqual(webWire.hits, []));
  for (const [name, lines] of [...complaintsBefore, [standby.name, complaints(standby.log())]]) {
    await check(`${name} logged no errors`, () => assert.deepEqual(lines, []));
  }
}

main()
  .then(() => {
    log(`${passed} passed, ${failures.length} failed`);
    process.exitCode = failures.length ? 1 : 0;
  })
  .catch((error) => {
    console.error(error);
    // An interrupted run may still be waiting on something that will not come.
    process.exit(1);
  });
