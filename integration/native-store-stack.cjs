"use strict";

/**
 * Processes for the whole-site test: a scratch PostgreSQL container, the market
 * worker, two web replicas, and a tripwire where ClickHouse would be.
 *
 * Children get a fresh environment, not the caller's. A developer's `.env` or
 * shell can hold a real ClickHouse address, a Discord token or an error-report
 * DSN, and any of them would make this test talk to something it must not.
 */

const { execFile, spawn } = require("node:child_process");
const fs = require("node:fs");
const net = require("node:net");
const path = require("node:path");

const windows = process.platform === "win32";
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

/** Poll until `probe` returns something truthy, or explain what never came. */
async function waitFor(label, probe, { timeout = 60_000, interval = 250, alive = [] } = {}) {
  const deadline = Date.now() + timeout;
  let last;
  while (Date.now() < deadline) {
    for (const child of alive) child.assertRunning();
    try {
      const value = await probe();
      if (value) return value;
      last = value;
    } catch (error) {
      last = error;
    }
    await sleep(interval);
  }
  const detail = last instanceof Error ? last.message : JSON.stringify(last);
  throw new Error(`timed out after ${timeout / 1000}s waiting for ${label} (last: ${detail})`);
}

/** Run a command to completion. Rejects on a non-zero exit, with its stderr. */
function run(file, args, { input, ...options } = {}) {
  return new Promise((resolve, reject) => {
    const child = execFile(
      file,
      args,
      { maxBuffer: 256 * 1024 * 1024, windowsHide: true, ...options },
      (error, stdout, stderr) => {
        if (error) {
          reject(new Error(`${path.basename(file)} ${args[0]} failed: ${stderr || error.message}`));
        } else {
          resolve(stdout);
        }
      },
    );
    child.stdin.on("error", () => {});
    child.stdin.end(input ?? "");
  });
}

async function freePorts(count) {
  const servers = await Promise.all(
    Array.from({ length: count }, async () => {
      const server = net.createServer();
      await new Promise((resolve, reject) => {
        server.once("error", reject);
        server.listen(0, "127.0.0.1", resolve);
      });
      return server;
    }),
  );
  const ports = servers.map((server) => server.address().port);
  await Promise.all(servers.map((server) => new Promise((resolve) => server.close(resolve))));
  return ports;
}

/**
 * Listens where ClickHouse is expected and records whoever connects. A closed
 * port would only prove that calls fail. This shows whether they were made.
 */
async function startTripwire(name) {
  const hits = [];
  const server = net.createServer((socket) => {
    const hit = { at: new Date().toISOString(), request: "" };
    hits.push(hit);
    socket.on("error", () => {});
    socket.once("data", (data) => {
      hit.request = data.toString("latin1").split("\r\n")[0].slice(0, 200);
      socket.end("HTTP/1.1 503 Service Unavailable\r\ncontent-length: 0\r\nconnection: close\r\n\r\n");
    });
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  return {
    name,
    url: `http://127.0.0.1:${server.address().port}`,
    hits,
    close: () => new Promise((resolve) => server.close(resolve)),
  };
}

const user = "ultros";

/** What the test needs from PostgreSQL, however it was started. */
const database = ({ port, psql, stop }) => ({
  url: `postgres://${user}@127.0.0.1:${port}/${user}`,
  psql,
  /** Rows of one query, as arrays of strings. */
  async rows(sql) {
    const out = await psql(sql, "-At", "-F", "\t", "-v", "ON_ERROR_STOP=1");
    return out.split(/\r?\n/).filter(Boolean).map((line) => line.split("\t"));
  },
  stop,
});

/** PostgreSQL from local binaries, for machines without Docker. */
async function startLocalPostgres({ bin, dir }) {
  const tool = (name) => path.join(bin, windows ? `${name}.exe` : name);
  const data = path.join(dir, "postgres");
  await run(tool("initdb"), ["-D", data, "-U", user, "-A", "trust", "-E", "UTF8", "--no-locale", "--no-sync"]);
  const [port] = await freePorts(1);
  const log = fs.openSync(path.join(dir, "postgres.log"), "w");
  const server = spawn(
    tool("postgres"),
    ["-D", data, "-p", String(port), "-c", "listen_addresses=127.0.0.1", "-c", "unix_socket_directories=", "-c", "fsync=off"],
    { stdio: ["ignore", log, log], windowsHide: true },
  );
  fs.closeSync(log);
  const exited = new Promise((resolve) => server.once("exit", resolve));
  const stop = async () => {
    server.kill("SIGINT");
    await exited;
  };
  const connect = (name, input, ...args) =>
    run(tool("psql"), ["-h", "127.0.0.1", "-p", String(port), "-U", user, "-d", name, "-Xq", ...args], { input });
  try {
    await waitFor("PostgreSQL", () => connect("postgres", `CREATE DATABASE ${user};`, "-v", "ON_ERROR_STOP=1").then(() => true));
  } catch (error) {
    await stop();
    throw error;
  }
  return database({ port, psql: (input, ...args) => connect(user, input, ...args), stop });
}

async function startPostgres({ image, name, bin, dir }) {
  if (bin) return startLocalPostgres({ bin, dir });
  const docker = (...args) => run("docker", args);
  await docker(
    "run", "--detach", "--rm", "--name", name,
    "--publish", "127.0.0.1::5432",
    // Trust is safe for a throwaway database that only loopback can reach.
    "--env", "POSTGRES_HOST_AUTH_METHOD=trust",
    "--env", `POSTGRES_USER=${user}`,
    "--env", `POSTGRES_DB=${user}`,
    // Nothing here has to survive a power cut.
    "--tmpfs", "/var/lib/postgresql/data",
    image, "-c", "fsync=off",
  );
  const psql = (input, ...args) =>
    run("docker", ["exec", "--interactive", name, "psql", "-U", user, "-d", user, "-Xq", ...args], { input });
  try {
    // The image starts a socket-only server to initialize itself, so ask over TCP.
    await waitFor("PostgreSQL", () =>
      docker("exec", name, "psql", "-h", "127.0.0.1", "-U", user, "-d", user, "-Xqc", "SELECT 1"));
    const port = (await docker("port", name, "5432/tcp")).trim().split("\n")[0].split(":").pop();
    return database({ port, psql, stop: () => docker("rm", "--force", name) });
  } catch (error) {
    await docker("rm", "--force", name).catch(() => {});
    throw error;
  }
}

/** One server process, its log file and its lifecycle. */
class Server {
  constructor({ name, bin, cwd, env, logDir }) {
    this.name = name;
    this.url = `http://127.0.0.1:${env.PORT}`;
    this.logPath = path.join(logDir, `${name}.log`);
    const inherited = Object.fromEntries(
      ["PATH", "Path", "SystemRoot", "TEMP", "TMP", "HOME", "USERPROFILE"]
        .filter((key) => process.env[key] !== undefined)
        .map((key) => [key, process.env[key]]),
    );
    const log = fs.openSync(this.logPath, "w");
    this.child = spawn(bin, [], {
      cwd,
      env: { ...inherited, NO_COLOR: "1", RUST_BACKTRACE: "1", ...env },
      stdio: ["ignore", log, log],
      windowsHide: true,
    });
    fs.closeSync(log);
    this.stopping = false;
    this.exited = new Promise((resolve) => {
      this.child.once("error", (error) => resolve({ error }));
      this.child.once("exit", (code, signal) => resolve({ code, signal }));
    }).then((exit) => (this.exit = exit));
  }

  log() {
    return fs.readFileSync(this.logPath, "utf8");
  }

  assertRunning() {
    if (this.exit && !this.stopping) {
      throw new Error(
        `${this.name} exited early (${JSON.stringify(this.exit)}):\n${this.log().split("\n").slice(-40).join("\n")}`,
      );
    }
  }

  async healthy(timeout = 120_000) {
    await waitFor(
      `${this.name} to become healthy`,
      async () => (await fetch(`${this.url}/healthz`, { signal: AbortSignal.timeout(2_000) })).ok,
      { timeout, alive: [this] },
    );
  }

  /** Shut down the way a deploy does. Windows has no SIGTERM, so it is killed. */
  async stop() {
    if (this.exit) return this.exit;
    this.stopping = true;
    this.child.kill("SIGTERM");
    const exit = await Promise.race([this.exited, sleep(35_000).then(() => undefined)]);
    if (exit === undefined) {
      await this.kill();
      throw new Error(`${this.name} did not stop within 35 seconds`);
    }
    if (!windows && exit.code !== 0) {
      throw new Error(`${this.name} did not stop cleanly: ${JSON.stringify(exit)}`);
    }
    return exit;
  }

  /** Power cut: no drain, no flush, no goodbye to PostgreSQL. */
  async kill() {
    this.stopping = true;
    this.child.kill("SIGKILL");
    return this.exited;
  }
}

module.exports = { Server, freePorts, run, sleep, startPostgres, startTripwire, waitFor, windows };
