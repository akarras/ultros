# Testing the move from ClickHouse to the native store

`./scripts/run_native_e2e.sh` runs the whole site through the steps of the [rollout plan](superpowers/plans/2026-12-23-native-store-rollout.md), in two scenarios. Both run in CI after the Rust checks. Once built they take about five minutes together.

| Scenario | ClickHouse | Question |
| --- | --- | --- |
| `absent` | A tripwire that records every connection | Does the site need ClickHouse for anything? |
| `modes` | A real server | Does each mode give the same right answers, and is there a way back? |

Each starts the production split: one market worker and two web replicas, on a scratch PostgreSQL and a stand-in for Universalis. Everything it creates is temporary, and it ignores your `.env`.

Expected numbers are worked out in [`native-store-fixture.cjs`](../integration/native-store-fixture.cjs) from the raw sales. They are never read back from the server or a database, so a mistake shared by the store and its importer still shows up. The same expectations go to ClickHouse and to the store.

## Without ClickHouse

| Step | What happens | What it proves |
| --- | --- | --- |
| 1 | The worker runs on ClickHouse settings and catches up on history. | The tripwire works: it sees the ClickHouse calls. |
| 2 | Capture is switched on. A sale and two listing changes arrive over the websocket. | New rows reach the store through PostgreSQL. |
| 3 | Closed years are built and installed beside the running worker. A copy of the store is certified while new sales arrive. | The steps of the rollout plan work, and the store matches PostgreSQL row for row. |
| 4 | ClickHouse is stopped with the production SQL script. | Native mode refuses to start too early or on the wrong volume. |
| 5, 6 | The worker restarts on native. | Every analytics endpoint and the main pages are right, on both replicas. |
| 7 | A live sale and a cheaper listing arrive. | Both replicas show them. |
| 8 | 40 sales arrive and the worker is killed while a replacement waits. | The replacement takes over, and no sale is lost or counted twice. |
| 9 | Everything stops and the store is compared again. | It still matches PostgreSQL. |
| 10 | The store is backed up and restored, and a new database is filled from a dump and the store. The site starts there and keeps 30 days of sales. | The [move to a smaller server](superpowers/plans/2026-12-24-smaller-server.md) works: every endpoint and page is right, and a repeated old sale is not stored again. |
| 11 | That store is lost. Its backup is from before the site moved, so PostgreSQL is ahead of it. | The worker refuses the backup until it is brought up to date. Then the store has every sale again. Nobody called ClickHouse, and the logs have no errors. |

The tripwire is there because a closed port would only prove that calls fail.

## Beside ClickHouse

The first run of the worker is aged by 100 days in ClickHouse, and a few listings are added to that past. Listing windows, floors and receipts then have a history that PostgreSQL does not know.

| Step | What happens | What it proves |
| --- | --- | --- |
| 1, 2 | Every endpoint and page is asked with ClickHouse answering. | The expectations hold for what production runs today. |
| 3 | Capture is switched on. Sales are loaded from PostgreSQL and observations are exported from ClickHouse. | Both import paths work on a real export. |
| 4 | `shadow`, with every answer compared. | No difference between the backends is unexplained. |
| 5 | `native`, with ClickHouse still written. | The store gives the same answers, including listing windows from before capture, and ClickHouse stays current. |
| 6 | ClickHouse is stopped. A few sales and a listing arrive. | The site carries on. |
| 7 | What ClickHouse missed is replayed into it, and it answers again. | The way back works, and nothing is there twice. |

The explained differences are listed at the top of [`native-store-modes.cjs`](../integration/native-store-modes.cjs), with their reasons.

## Running it

Name a scenario to run only that one: `./scripts/run_native_e2e.sh modes`. It needs Docker for the databases and Python 3.11 for the export and replay scripts.

| Setting | Effect |
| --- | --- |
| `SKIP_BUILD=1` | Test the binaries already in `target/debug`. |
| `KEEP=1` | Leave the site running at the end and print its addresses. Ctrl+C stops it. |
| `ULTROS_BIN`, `IMPORT_BIN` | Test other binaries, for example an older build. |
| `SITE_DIR` | Browser assets to serve. Defaults to `target/site`. |
| `POSTGRES_IMAGE`, `CLICKHOUSE_IMAGE` | Default to `postgres:17-alpine` and `clickhouse/clickhouse-server:25.4`. |
| `POSTGRES_BIN` | Directory with `initdb`, `postgres` and `psql`, to run without Docker. |
| `CLICKHOUSE_BIN` | A `clickhouse` program, to run without Docker. |

If a check fails, the run carries on and lists everything wrong at the end. The server logs and the store stay in the temporary folder it prints.

The pages are checked as the server renders them, not in a browser. To run the browser suite on native data, build the assets, keep the site up and point the suite at it:

```bash
cargo leptos build --frontend-only
KEEP=1 ./scripts/run_native_e2e.sh absent
# in another terminal, with a web address from the output
npm --prefix integration ci   # once, this also downloads the browser
BASE_URL=http://127.0.0.1:<port> npm --prefix integration run test:desktop
```

## What it does not cover

- **Moving one family of reads at a time.** `ULTROS_ANALYTICS_READS` is only tested in the server's unit tests.
- **Production size.** The market has five worlds, four items and about 1,200 sales.
- **Failing disks and a stopped PostgreSQL.** Only a killed worker is tested here.
- **Anything outside the servers**, such as alerts, Discord and signing in.

## Tests that need a database

`./scripts/check_databases.sh` starts PostgreSQL and ClickHouse in Docker and runs the Rust tests that are ignored without them: delivery, restarts, removing old sales, bringing a restored store up to date, the SQL of the way back, and the ClickHouse queries that the store is compared with. CI runs it too. Tests for unrelated features that need PostgreSQL are not part of it.
