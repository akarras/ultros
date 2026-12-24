# Testing the site without ClickHouse

`./scripts/run_native_e2e.sh` runs the whole site on the native store with no ClickHouse anywhere. It takes about a minute once built, and runs in CI after the Rust checks. PostgreSQL comes from Docker, or from local programs with `POSTGRES_BIN`.

It starts the production split: one market worker and two web replicas, on a scratch PostgreSQL and a stand-in for Universalis. Everything it creates is temporary, and it ignores your `.env`.

## What it does

| Step | What happens | What it proves |
| --- | --- | --- |
| 1 | The worker runs on ClickHouse settings and catches up on history. | The tripwire works: it sees the ClickHouse calls. |
| 2 | Capture is switched on. A sale and two listing changes arrive over the websocket. | New rows reach the store through PostgreSQL. |
| 3 | Closed years are built and installed beside the running worker. A copy of the store is certified while new sales arrive. | The steps of the rollout plan work, and the store matches PostgreSQL row for row. |
| 4 | ClickHouse is stopped with the production SQL script. | Native mode refuses to start too early or on the wrong volume. |
| 5, 6 | The worker restarts on native. | Every analytics endpoint and the main pages are right, on both replicas. |
| 7 | A live sale and a cheaper listing arrive. | Both replicas show them. |
| 8 | 40 sales arrive and the worker is killed while a replacement waits. | The replacement takes over, and no sale is lost or counted twice. |
| 9 | Everything stops and the store is compared again. | It still matches, nobody called ClickHouse, and the logs have no errors. |

A **tripwire** listens where ClickHouse would be and records every connection. A closed port would only prove that calls fail.

Expected numbers are worked out in [`native-store-fixture.cjs`](../integration/native-store-fixture.cjs) from the raw sales. They are never read back from the server or PostgreSQL, so a mistake shared by the store and its importer still shows up.

## Running it

| Setting | Effect |
| --- | --- |
| `SKIP_BUILD=1` | Test the binaries already in `target/debug`. |
| `KEEP=1` | Leave the site running after step 8 and print its addresses. Ctrl+C stops it. |
| `ULTROS_BIN`, `IMPORT_BIN` | Test other binaries, for example an older build. |
| `SITE_DIR` | Browser assets to serve. Defaults to `target/site`. |
| `POSTGRES_IMAGE` | Defaults to `postgres:17-alpine`. |
| `POSTGRES_BIN` | Directory with `initdb`, `postgres` and `psql`, to run without Docker. |

If a check fails, the run carries on and lists everything wrong at the end. The server logs and the store stay in the temporary folder it prints.

The pages are checked as the server renders them, not in a browser. To run the browser suite on native data, build the assets, keep the site up and point the suite at it:

```bash
cargo leptos build --frontend-only
KEEP=1 ./scripts/run_native_e2e.sh
# in another terminal, with a web address from the output
npm --prefix integration ci   # once, this also downloads the browser
BASE_URL=http://127.0.0.1:<port> npm --prefix integration run test:desktop
```

## What it does not cover

- **ClickHouse running beside the store.** The `clickhouse`, `shadow` and mixed modes still need a stack with a real ClickHouse.
- **Listing windows with data.** `listing_stats?window=` needs at least a day of listing history, which only an import from ClickHouse can provide. The test checks that it is refused until then.
- **Production size.** The market has five worlds, four items and about 900 sales.
- **Failing disks and a stopped PostgreSQL.** Only a killed worker is tested here.
- **Anything outside the servers**, such as alerts, Discord and signing in.
