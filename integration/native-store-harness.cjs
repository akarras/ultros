"use strict";

/**
 * What the whole-site tests share: the production split on a scratch
 * PostgreSQL and a stand-in market feed, one line per check, and a run that
 * reports everything wrong instead of stopping at the first failure.
 */

const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const { visibleText } = require("./native-store-checks.cjs");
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
  clickhouse: process.env.CLICKHOUSE_IMAGE ?? "clickhouse/clickhouse-server:25.4",
  clickhouseBin: process.env.CLICKHOUSE_BIN,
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

/** Run `scenario` on a fresh site and set the exit code. */
async function runSite(name, scenario) {
  for (const file of [settings.server, settings.importer]) {
    assert(fs.existsSync(file), `${file} is missing. Run scripts/run_native_e2e.sh to build it.`);
  }
  const root = fs.mkdtempSync(path.join(os.tmpdir(), `ultros-${name}-e2e-`));
  const cleanup = [];
  let interrupted = false;
  const interrupt = new Promise((resolve) => process.once("SIGINT", resolve)).then(() => (interrupted = true));
  let finished = false;
  try {
    await Promise.race([startSite({ root, cleanup, name }).then(scenario).then(() => (finished = true)), interrupt]);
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

/**
 * PostgreSQL, the market feed and two addresses for web replicas. Nothing of
 * Ultros runs yet. A web replica never has a reason to call ClickHouse, in any
 * mode, so theirs is always a tripwire.
 */
async function startSite({ root, cleanup, name }) {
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

  log("starting PostgreSQL and the stand-in feed");
  const [db, feed, webWire, ports] = await Promise.all([
    startPostgres({
      image: settings.postgres,
      name: `ultros-${name}-e2e-pg-${process.pid}`,
      bin: settings.postgresBin,
      dir: root,
    }),
    startStandIn({ worlds: market.WORLDS, market: fixture }),
    startTripwire("web"),
    freePorts(6),
  ]);
  cleanup.push(db.stop, feed.close, webWire.close);

  const common = {
    UNIVERSALIS_URL: feed.url,
    ULTROS_MARKET_TOKEN: "native-e2e-only",
    POSTGRES_MAX_CONNECTIONS: "15",
    POSTGRES_MIN_CONNECTIONS: "1",
    LEPTOS_SITE_ROOT: "site",
    LEPTOS_OUTPUT_NAME: "ultros",
    RUST_LOG: "warn,ultros=info",
  };
  const launch = (server, env) => {
    const child = new Server({ name: server, bin: settings.server, cwd: app, env: { ...common, DATABASE_URL: site.db.url, ...env }, logDir });
    cleanup.push(() => child.kill());
    return child;
  };
  const site = {
    root, cleanup, store, now, db, feed, webWire,
    /** Where the worker finds ClickHouse. */
    clickhouse: {},
    metricsUrl: `http://127.0.0.1:${ports[1]}/metrics`,
    // A replacement worker waits for the lease before it binds, so both can use
    // one address, like two containers behind one service name.
    worker: (server, env = {}) =>
      launch(server, {
        ULTROS_ROLES: "ingest,market",
        PORT: String(ports[0]),
        METRICS_PORT: String(ports[1]),
        // The stand-in has no 16,000-item board to sweep. Catch-up stays on.
        ULTROS_DISABLE_AUTOMATIC_RECONCILIATION: "true",
        ...site.clickhouse,
        ...env,
      }),
    webs: (...names) =>
      (names.length ? names : ["web-a", "web-b"]).map((server, index) =>
        launch(server, {
          ULTROS_ROLES: "web",
          PORT: String(ports[2 + 2 * index]),
          METRICS_PORT: String(ports[3 + 2 * index]),
          HOSTNAME: `http://127.0.0.1:${ports[2 + 2 * index]}`,
          ULTROS_MARKET_URL: `http://127.0.0.1:${ports[0]}`,
          ULTROS_SKIP_MIGRATIONS: "true",
          CLICKHOUSE_URL: webWire.url,
          DISCORD_CLIENT_ID: "0",
          DISCORD_CLIENT_SECRET: "unused",
          KEY: "native-e2e-cookie-key-".repeat(4),
        })),
  };

  // The switches of the rollout plan.
  site.capture = { ULTROS_NATIVE_INGEST: "on", ULTROS_STORE_DIR: store };
  site.native = { ...site.capture, ULTROS_ANALYTICS_BACKEND: "native", ULTROS_CLICKHOUSE_WRITES: "off" };

  site.queues = async () => {
    const [[sales, events, quarantined, clickhouse]] = await site.db.rows(
      `SELECT (SELECT count(*) FROM native_sale_outbox), (SELECT count(*) FROM native_market_outbox),
              (SELECT count(*) FROM native_sale_outbox WHERE quarantined_reason IS NOT NULL)
            + (SELECT count(*) FROM native_market_outbox WHERE quarantined_reason IS NOT NULL),
              (SELECT count(*) FROM clickhouse_sale_outbox)`);
    return {
      sales: Number(sales), events: Number(events), quarantined: Number(quarantined), clickhouse: Number(clickhouse),
    };
  };
  site.landed = (alive, options) =>
    waitFor("PostgreSQL to match the feed", async () => {
      const [[sales, listings]] = await site.db.rows(
        "SELECT (SELECT count(*) FROM sale_history), (SELECT count(*) FROM active_listing)");
      assert.deepEqual([Number(sales), Number(listings)], [feed.sales.length, feed.listings.length]);
      return true;
    }, { alive, ...options });
  site.drained = (alive) =>
    waitFor("the native queues to drain", async () => {
      const { sales, events } = await site.queues();
      return sales + events === 0;
    }, { alive });
  /** A new worker is healthy before it has its prices and statistics. */
  site.refreshed = (alive, server) =>
    waitFor("prices and statistics", async () => {
      const paths = [
        ...[1, 7, 30, 90].map((days) => `sale_stats/Gilgamesh?window=${days}`),
        "listing_stats/Gilgamesh", "cheapest/Gilgamesh",
      ];
      const answers = await Promise.all(paths.map((path) => request(`${server.url}/api/v1/${path}`)));
      return answers.every(({ status }) => status === 200);
    }, { alive, timeout: 120_000, interval: 1_000 });
  /** A native worker answers from the last board until it has read this one from PostgreSQL. */
  site.boarded = (server) =>
    waitFor("the listing board", () => server.log().includes("refreshed native listing_alive"), { alive: [server] });
  site.subscribed = (alive) =>
    waitFor("the live socket", () => feed.subscribed("sales/add", "listings/add", "listings/remove"), { alive });

  // Live changes, all to one item on one world.
  const [gilgamesh] = market.WORLDS;
  site.liveSale = (price, buyer = "Live Buyer") => ({
    world: gilgamesh.id, item: 5057, hq: false, price, quantity: 2, buyer,
    soldAt: market.freeSecond(feed.sales, 5057, Math.floor(Date.now() / 1000) - 2),
  });
  site.liveListing = (price, options) => market.listing(gilgamesh, 5057, false, {
    price, quantity: 1, reviewedAt: Math.floor(Date.now() / 1000), ...options,
  });
  /** A sale, a listing that is gone and one that is new. */
  site.trade = () => {
    feed.sell(site.liveSale(21_111));
    feed.unlist(feed.listings.find((row) => row.world === gilgamesh.id && row.item === 5057 && !row.hq));
    feed.list(site.liveListing(20_005, { retainer: 1, quantity: 3, tag: "-live" }));
  };

  // History, with the tool from the production image.
  site.tool = (command, args, input) => run(settings.importer, [command, ...args], { input });
  site.years = async () =>
    (await site.db.rows("SELECT DISTINCT extract(year FROM sold_date)::int FROM sale_history ORDER BY 1"))
      .map(([year]) => Number(year));
  /** Start the installation, let it check its files, then stop the worker for it. */
  site.install = async (from, active) => {
    const installing = site.tool("install", ["--input", from, "--store-dir", store]);
    const [output] = await Promise.all([installing, sleep(1_000).then(() => active.stop())]);
    return output;
  };
  site.reconcile = async (years) => {
    for (const year of years) {
      const rows = await site.db.psql(await site.tool("snapshot-sql", ["--year", String(year)]));
      await site.tool("reconcile-snapshot", ["--store-dir", store, "--year", String(year)], rows);
    }
  };
  site.merge = async (year) => {
    const rows = await site.db.psql(await site.tool("postgres-live-sql", ["--year", String(year)]));
    await site.tool("merge-snapshot", ["--store-dir", store, "--year", String(year)], rows);
  };
  site.script = (file) => fs.readFileSync(path.join(repo, "scripts", file), "utf8");
  /** Retire ClickHouse in PostgreSQL, with every writer stopped. */
  site.retire = () => {
    const id = fs.readFileSync(path.join(store, "native-sale-store-id"), "utf8").trim();
    return site.db.psql(site.script("analytics-stop-clickhouse.sql"), "-v", `store_id=${id}`);
  };
  return site;
}

function finish() {
  log(`${passed} passed, ${failures.length} failed`);
  process.exitCode = failures.length ? 1 : 0;
}

/** Entry point of a scenario. */
function main(name, scenario) {
  runSite(name, scenario).then(finish).catch((error) => {
    console.error(error);
    // An interrupted run may still be waiting on something that will not come.
    process.exit(1);
  });
}

module.exports = { check, complaints, get, log, main, repo, settings, through };
