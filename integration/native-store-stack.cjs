"use strict";

/**
 * Processes for the whole-site tests: scratch databases, the market worker, two
 * web replicas, and a tripwire where ClickHouse would be.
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

/**
 * What the tests need from PostgreSQL, however it was started. `client` runs one
 * of its programs against the server. `psqlIn` runs a script that reads files
 * from a directory.
 */
const database = ({ port, client, psqlIn, stop }, name = user) => {
  const psql = (input, ...args) => client("psql", ["-d", name, "-Xq", ...args], input);
  return {
    url: `postgres://${user}@127.0.0.1:${port}/${name}`,
    psql,
    psqlIn,
    /** Rows of one query, as arrays of strings. */
    async rows(sql) {
      const out = await psql(sql, "-At", "-F", "\t", "-v", "ON_ERROR_STOP=1");
      return out.split(/\r?\n/).filter(Boolean).map((line) => line.split("\t"));
    },
    /**
     * Restore a dump into a new database, with one table left empty. `fill` runs
     * before indexes and triggers exist, as when a real server is moved.
     */
    async copyTo(other, empty, fill) {
      const dump = (...sections) =>
        client("pg_dump", ["-d", name, `--exclude-table-data=${empty}`, ...sections.map((it) => `--section=${it}`)]);
      const [tables, indexes] = [await dump("pre-data", "data"), await dump("post-data")];
      await psql(`CREATE DATABASE ${other};`, "-v", "ON_ERROR_STOP=1");
      const copy = database({ port, client, psqlIn, stop }, other);
      await copy.psql(tables, "-v", "ON_ERROR_STOP=1");
      await fill(copy);
      await copy.psql(indexes, "-v", "ON_ERROR_STOP=1");
      return copy;
    },
    stop,
  };
};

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
  const client = (program, args, input, options) =>
    run(tool(program), ["-h", "127.0.0.1", "-p", String(port), "-U", user, ...args], { input, ...options });
  try {
    await waitFor("PostgreSQL", () =>
      client("psql", ["-d", "postgres", "-Xqc", `CREATE DATABASE ${user}`]).then(() => true));
  } catch (error) {
    await stop();
    throw error;
  }
  return database({
    port, stop, client,
    psqlIn: (dir, input) => client("psql", ["-d", user, "-Xq"], input, { cwd: dir }),
  });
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
  const client = (program, args, input) =>
    run("docker", ["exec", "--interactive", name, program, "-U", user, ...args], { input });
  try {
    // The image starts a socket-only server to initialize itself, so ask over TCP.
    await waitFor("PostgreSQL", () =>
      docker("exec", name, "psql", "-h", "127.0.0.1", "-U", user, "-d", user, "-Xqc", "SELECT 1"));
    const port = (await docker("port", name, "5432/tcp")).trim().split("\n")[0].split(":").pop();
    return database({
      port, client,
      stop: () => docker("rm", "--force", name),
      async psqlIn(dir, input) {
        await docker("cp", dir, `${name}:/tmp/files`);
        return run("docker", ["exec", "-i", "-w", "/tmp/files", name, "psql", "-U", user, "-d", user, "-Xq"], { input });
      },
    });
  } catch (error) {
    await docker("rm", "--force", name).catch(() => {});
    throw error;
  }
}

const PASSWORD = "native-e2e-only";

/** What a local ClickHouse needs to run beside others on one machine. */
const clickhouseConfig = ({ dir, http, tcp }) => `<clickhouse>
  <logger><level>warning</level><log>${dir}/server.log</log><errorlog>${dir}/error.log</errorlog></logger>
  <listen_host>127.0.0.1</listen_host>
  <http_port>${http}</http_port>
  <tcp_port>${tcp}</tcp_port>
  <path>${dir}/data/</path>
  <tmp_path>${dir}/tmp/</tmp_path>
  <part_log><database>system</database><table>part_log</table></part_log>
  <user_directories><users_xml><path>${dir}/users.xml</path></users_xml></user_directories>
</clickhouse>
`;
const clickhouseUsers = `<clickhouse>
  <profiles><default/></profiles>
  <quotas><default/></quotas>
  <users><${user}>
    <password>${PASSWORD}</password>
    <networks><ip>127.0.0.1</ip></networks>
    <profile>default</profile>
    <quota>default</quota>
  </${user}></users>
</clickhouse>
`;

/** A real ClickHouse that can be stopped and started again with its data. */
async function startClickhouse({ image, name, bin, dir }) {
  const [http, tcp] = await freePorts(2);
  const login = ["--user", user, "--password", PASSWORD];
  let server;
  let backend;
  if (bin) {
    const home = path.join(dir, "clickhouse");
    fs.mkdirSync(home);
    fs.writeFileSync(path.join(home, "config.xml"), clickhouseConfig({ dir: home, http, tcp }));
    fs.writeFileSync(path.join(home, "users.xml"), clickhouseUsers);
    const start = () => {
      const log = fs.openSync(path.join(home, "console.log"), "a");
      const child = spawn(bin, ["server", `--config-file=${path.join(home, "config.xml")}`], {
        cwd: home, stdio: ["ignore", log, log],
      });
      fs.closeSync(log);
      server = { child, exited: new Promise((resolve) => child.once("exit", resolve)) };
    };
    const stop = async () => {
      server.child.kill("SIGTERM");
      await server.exited;
    };
    backend = { start, stop, remove: stop, client: [bin, "client", "--host", "127.0.0.1", "--port", String(tcp), ...login] };
    start();
  } else {
    const docker = (...args) => run("docker", args);
    await docker(
      "run", "--detach", "--name", name,
      "--env", `CLICKHOUSE_DB=${user}`, "--env", `CLICKHOUSE_USER=${user}`, "--env", `CLICKHOUSE_PASSWORD=${PASSWORD}`,
      "--ulimit", "nofile=262144:262144",
      "--publish", `127.0.0.1:${http}:8123`,
      image,
    );
    backend = {
      start: () => docker("start", name),
      stop: () => docker("stop", "--time", "60", name),
      remove: () => docker("rm", "--force", "--volumes", name),
      client: ["docker", "exec", "--interactive", name, "clickhouse-client", ...login],
    };
  }
  const [program, ...args] = backend.client;
  const query = (sql, database = user) => run(program, [...args, "--database", database], { input: sql });
  // The image starts a temporary server for its setup that has no HTTP port.
  const ready = () =>
    waitFor("ClickHouse", async () => {
      const response = await fetch(`http://127.0.0.1:${http}/ping`, { signal: AbortSignal.timeout(2_000) });
      if (!response.ok) return false;
      await query(`CREATE DATABASE IF NOT EXISTS ${user}`, "default");
      return true;
    }, { timeout: 120_000 });
  try {
    await ready();
  } catch (error) {
    await Promise.resolve(backend.remove()).catch(() => {});
    throw error;
  }
  return {
    env: {
      CLICKHOUSE_URL: `http://127.0.0.1:${http}`,
      CLICKHOUSE_DATABASE: user, CLICKHOUSE_USER: user, CLICKHOUSE_PASSWORD: PASSWORD,
    },
    /** Command line of a client, for the operator scripts. */
    client: backend.client,
    database: user,
    query,
    /** One number. */
    count: async (sql) => Number(await query(sql)),
    stop: async () => backend.stop(),
    start: async () => {
      await backend.start();
      await ready();
    },
    remove: async () => backend.remove(),
  };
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

module.exports = {
  Server, freePorts, run, sleep, startClickhouse, startPostgres, startTripwire, waitFor, windows,
};
