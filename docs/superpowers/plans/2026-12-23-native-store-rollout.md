# Native store rollout

How we get from "merged but switched off" to running Ultros without ClickHouse. The [retirement runbook](2026-12-14-retire-clickhouse.md) has the file formats, failure handling and measurements behind each step.

**Update, December 24, 2026:** the site is going to [move to a smaller server](2026-12-24-smaller-server.md). Stages 0 to 4 stay as they are. Stages 5 to 7 then happen there, and ClickHouse is left behind instead of switched off.

## Where we are

Checked against `main` and production on December 30, 2026.

- The store has recorded every sale and market event since December 27, 07:37 UTC (stage 2).
- Players get the listing board from the store since December 29, 20:17 UTC, and price floors and undercut pressure since December 30, 04:52 UTC (stage 5). Everything else still comes from ClickHouse.
- The event history is loaded: 624 million listing changes, price floors, receipts and anchors from September 7 onwards. Every row was read back and matched the export.
- The sales history is loaded in two parts: 2013 to 2025 on December 30, and 2026 once it is a closed year, so from January 1, 2027 UTC. Certification follows for all years together.
- The code has a read switch for each of six query families, separate write switches, shadow comparison, backup and rollback scripts. Unsafe combinations refuse to start.
- Web replicas never contact ClickHouse. They ask the market worker, so only that one process needs the store's volume.
- The store holds 1.78 billion sales and 554 million events within the memory limits in the runbook.
- ClickHouse's largest refresh peaks at 5.3 GiB for one query. The store's largest peaks at 342 MiB of process memory.

## What is missing

| # | Gap | Why it blocks |
| --- | --- | --- |
| 1 | The [whole-site test](../../native-store-e2e.md) covers all four modes, but not a stopped PostgreSQL, a full disk, or a kill during a seal or a merge. | These are only tested in parts. |
| 7 | 370 combined-world medians differ from ClickHouse by more than the tolerance. | Expected from its estimates, but unexplained differences must not reach players. |
| 8 | The production host has corrupted data in two unrelated programs. | See the hardware gate below. |

Closed since, and ready to use once deployed:

| # | Was missing | Now |
| --- | --- | --- |
| 1 | Shadow, native and the way back on the whole site | `run_native_e2e.sh modes` goes through every mode beside a real ClickHouse. |
| 2 | Database tests in CI | `check_databases.sh` runs the delivery, restart and rollback tests that were run by hand. |
| 3 | The import tool in the production image | It is at `/app/ultros-store-import`. |
| 4 | Certifying without a long stop | `copy-store` and `certify-history` compare a linked copy while the worker runs. |
| 5 | Installing prepared files into a live volume | `install` checks them while the worker runs, then links them in a moment. |
| 6 | Alerts for a stalled queue | The worker reports a stalled queue, quarantined rows and a nearly full disk to the error tracker. No Prometheus is needed. The [dashboard](../../grafana-native-store-dashboard.json) is there for when it is back. |

These defects turned up on the way, and all are fixed:

- The first captured days are also in that year's archive, and the price heatmap counted their sales twice.
- Market heat put items in the game's own four groups instead of the five on the dashboard, and counted both qualities of an item as two.
- Top movers with equal values changed places between requests.
- A worker that was stopped during a ClickHouse refresh waited for it until its 30 seconds were up. A deploy then took that much longer and ended as a failed stop.
- About a minute after most starts the worker answered nothing for 30 to 60 seconds. It was reading 16 million recent sales, and PostgreSQL sent them faster than it could take them in. The loop never waited, so its thread never went back to watching the network for all the others. Long reads now pause regularly.

## Stages

Each stage can be undone on its own. Production deploys `main` automatically, so merging is a deploy. The switches keep new code inactive until its stage.

| Stage | Result | Production change | Leave when |
| --- | --- | --- | --- |
| 0. Healthy baseline | Numbers we can compare against | ClickHouse repair, metrics back on, memory test | Refreshes succeed and metrics cover a week |
| 1. End-to-end proof | The whole site passes with no ClickHouse | None | All four modes pass in CI |
| 2. Capture | New sales and events recorded in both stores | Worker gets a volume and one switch | A week without backlog or quarantined rows |
| 3. Load history | The store has everything ClickHouse has | Short worker restarts | Every year and stream reconciles exactly |
| 4. Shadow | Native answers compared with real traffic | One switch | Every difference is explained |
| 5. Native reads | Players see native answers | One switch per family | Two weeks with no regression |
| 6. ClickHouse off | ClickHouse stopped, volume kept | Coordinated stop | Rollback rehearsed, window closed |
| 7. Smaller PostgreSQL | The rest of the memory goal | Settings, one at a time | The full stack holds under 16 GiB |

Stages 0 and 1 are independent and can start together. Stage 2 needs neither, only this change deployed.

### 0. Healthy baseline

- Repair the damaged `listing_events` part with the [recovery guide](../../clickhouse-recovery.md). `listing_alive` has not refreshed since December 18. Stage 3 also depends on this, because the event export reads every row and would fail there.
- Start Prometheus again and import [the dashboard](../../grafana-native-store-dashboard.json). The alerts do not depend on it.
- Record a week of refresh times, API latency, error rates and memory.

**Hardware gate.** ClickHouse found flipped bits, and Prometheus found a damaged write-ahead log on the same host. Production runs in a virtual machine, which cannot see memory errors. Check the physical machine's kernel log and disk health first, then test its RAM for at least one full pass before stage 6. Until then ClickHouse and PostgreSQL both keep what the store has, so stages 1 to 5 can go ahead. After stage 6 the store has the only copy of listing, floor and receipt history. PostgreSQL runs on the same RAM, so a fault matters whatever we do here.

The disk of the virtual machine also stops for seconds at a time, reads included, while it asks for less than usual. Between December 20 and 24, 2026 that took up to 40 minutes a day and held up commits for as long as 39 seconds. Nothing inside the virtual machine explains it, so look for a failing drive, another machine on the same storage or a scheduled job on the host. Capture waits out such a stop and catches up afterwards.

### 1. End-to-end proof

**The ClickHouse-absent mode is done** and runs in CI. It found three defects that the unit tests and the full-size rehearsal had missed. Each would have broken pages at the first read switch, and all are fixed:

- A chart with no start date asks for all history, which was always refused. That is the item page's default.
- The listing board never finished a refresh, so listing statistics stayed unavailable.
- Floor history and undercut pressure were refused for the default range. They now start at the first covered time and say so.

**The other three modes are done too.** They run beside a real ClickHouse on the same stack: PostgreSQL, the market worker and two web replicas, seeded with a small synthetic market. A sale takes the whole path: websocket or catch-up, PostgreSQL, outbox, WAL, sealed file, refreshed table, worker API, web replica, page.

| Mode | ClickHouse | Checks |
| --- | --- | --- |
| `clickhouse` | Running | Today's behaviour, the reference |
| `shadow` | Running | Same pages, no unexplained differences |
| `native` | Running, writes on | Same pages from the store |
| `native` | **Container absent**, writes off | Right answers, no connection attempts, clean logs |

Listing windows are included, with 100 days of listing events imported from ClickHouse.

Still to do is the browser suite in each mode, and these faults:

- kill the worker during a WAL append, a seal and a merge (done for a burst of sales in delivery)
- stop PostgreSQL for a minute, then let the queue drain
- fill the store's disk, then free it
- start with a missing or mismatched volume, which must refuse to start (done for an empty one)
- return from native to ClickHouse with the delta replay (done)

### 2. Capture

Give the worker a persistent volume, set `ULTROS_STORE_DIR` and `ULTROS_NATIVE_INGEST=on`, and leave every read on ClickHouse. Without `ULTROS_STORE_DIR` the worker refuses to start: PostgreSQL binds itself to the first store it sees, and one inside the container would be gone after the next deploy.

Allow the worker 35 seconds to stop, as in `docker-compose.split.yml`. Watchtower has its own limit and kills after 30 seconds. That is safe, because a delivery is confirmed only once it is on disk, but the next start has more to recover.

**Done on December 27, 2026,** in time for the year to be loaded whole. The store records all of 2027 itself, and 2026 can be loaded as a closed year. If capture starts later, `merge-snapshot` has to add the missing days of 2027 with the worker stopped. That takes minutes for a few days and grows with each one.

The first start takes a short write lock on `sale_history` and `active_listing`. If it cannot get one within five seconds the worker exits, so do this in a quiet hour. Compare write latency on both tables before and after, since each insert now also queues a row.

**Undo.** Remove the switch and restart. Capture stays on in PostgreSQL and the queue keeps growing, so either resume within a few days or remove the subscription as the runbook describes.

### 3. Load history

Take every export **after** capture starts. A sale stored between an export and the start of capture would be in neither. `history-sql` refuses a database without capture.

From January 1, 2026 and every earlier year is closed. All of them can load from one export, which reads `sale_history` twice, and each further part reads it twice more. Run the exports in quiet hours and watch latency, the queues and refused chart requests: the export of December 30 slowed the disk enough to show the defect at the end of [stage 5](#5-native-reads).

The commands below run on the server. Each program is in the image that the worker runs, and nothing is written outside the two new directories. Mount the **parent** of the store, because a hard link cannot cross two mounts.

```bash
cd <directory with the compose file>
tool() { docker run --rm -i -v "$PWD:/host" ghcr.io/akarras/ultros:main /app/ultros-store-import "$@"; }
sql()  { docker exec -i postgres psql -U <user> -d ultros -Xq; }
```

1. **Build the years** beside the running worker.

   ```bash
   tool history-sql --from 2013 --through 2026 | sql | tool import-history --store-dir /host/native-build
   ```

2. **Add the event history.** Export the four streams from ClickHouse with `scripts/export_market_history.py` and add them to the same directory with `import-events`. End the export just after capture started, once ClickHouse's own queue has drained. Both stores stamp a listing change with the same observation time and a receipt with the same sale ID, so a row in both counts once. An export that ends earlier leaves a gap, and native reads for that period stay unavailable.

3. **Install.** The command first checks every file. When it asks for it, stop the worker. It finishes within seconds, then start the worker again.

   ```bash
   tool install --input /host/native-build --store-dir /host/native-store
   ```

4. **Certify.** Stop the worker, copy the store and start the export. Start the worker again as soon as the export prints `Snapshot taken`. The comparison takes as long as it needs.

   ```bash
   docker compose stop ultros-market
   tool copy-store --store-dir /host/native-store --output /host/native-copy
   tool history-sql --from 2013 --through 2026 | sql | tool certify-history --store-dir /host/native-copy
   ```

   It prints a line for each year. Sales that were still queued when the worker stopped are counted separately, and the queue delivers them. Any other difference fails that year.

5. **Bring the certificates back**, stopping the worker for a moment as in step 3. The coverage in the worker's log then reaches back to the oldest sale.

   ```bash
   tool install --input /host/native-copy --store-dir /host/native-store
   ```

6. **Take a backup**, restore it on another machine and verify it there. `backup` can read the copy, so the worker keeps running. Then delete `native-build` and `native-copy`.

**Undo.** Nothing to undo. No page reads the store yet, and ClickHouse is not touched.

### 4. Shadow

`ULTROS_ANALYTICS_BACKEND=shadow`. ClickHouse answers, and 10 in 1,000 answers are also computed natively and compared. A slow or wrong native answer cannot reach a player.

- Sort every difference into explained or defect, using the rules in section 4 of the runbook. Start with the 370 medians, for which PostgreSQL's exact percentile is the judge.
- Compare alert decisions as well as numbers. A small median change can send or suppress a notification.
- Raise the rate to 100 in 1,000 once memory and CPU are steady.

### 5. Native reads

Move one family at a time with `ULTROS_ANALYTICS_READS`, lowest risk first, with at least two days including a weekend peak for each:

1. `charts`: computed on request, easy to compare
2. `board`: the listing board. It needs no loaded history, so it can go first
3. `floors`: floor history and undercut pressure
4. `rollups`: sale statistics, used by every analyzer
5. `listings`: listing windows, the most expensive refresh
6. `live`: market pulse and trends

The native board was compared on December 27, 2026, and ClickHouse was the one that was wrong. It counted 12.10 million listings where PostgreSQL has 11.45 million, because a removal it never received leaves a listing for sale forever. Five boards that differed were checked against Universalis, which agreed with PostgreSQL each time.

ClickHouse rebuilds its board by replaying every listing event, which took about three quarters of its CPU time and disk reads. That job stops when `board` is `native`. After switching back, the old board is served until the first refresh has finished, which takes some minutes.

The price floors were compared on December 29, 2026, with the event history loaded. That history gives the same answers as ClickHouse. What the two recorded by themselves over 22 hours agreed 99.9% of the time, but about 2,600 differences lasted longer than a minute. The listing changes, which are identical in both, say which one was right: ClickHouse was wrong 886 times and the store 1,446 times. The store had two defects:

- After a restart the worker compares the whole board with the recorded floors and writes what differs. Reading the board takes about 20 seconds. The result was stamped with the time it was complete, so it undid every floor that had changed meanwhile.
- A board that sells out and gets a new listing within the same second has two floors with one timestamp. The cheaper one counted, which was the empty board. Now the last one recorded counts. A row from the comparison after a restart never counts more than a change of the same second.

Both are fixed. The order within a second is decided when reading, so that also corrects what is already recorded. The first restart with the fix repairs the floors that are wrong at that moment. What earlier restarts undid stays wrong in the history from December 27 until then. Compared again on December 30 before the switch: none of 1.86 million floors differed from PostgreSQL, and 89 did in ClickHouse.

The first export after the switch found a third defect. The store counted itself as current only after it had found its queue empty. With a slow disk every look found a few new rows, so 76 of 309 chart requests were refused within 12 minutes, although the store was never more than 8 seconds behind. A look that finds less than a full batch now counts too, for sales as well, and charts go on until delivery is 5 minutes behind. That is when the worker reports it as stalled.

For everything else ClickHouse stays current, so undoing a step is one switch and a restart. Go back if errors or p95 latency exceed the stage 0 baseline, or a refresh misses its interval twice in a row.

### 6. ClickHouse off

Needs the hardware gate, a restored backup from stage 3 and a rehearsed rollback on production-sized data.

1. Stop all writers, drain both queues and run `scripts/analytics-stop-clickhouse.sql`.
2. Start with `ULTROS_CLICKHOUSE_WRITES=off`, then stop the container. **Keep its volume.**
3. For the length of the rollback window, export a delta every day. `scripts/replay_market_delta.py` and `scripts/analytics-restore-clickhouse.sql` bring ClickHouse back up to date from it.
4. When the window closes, deleting the volume and removing the ClickHouse code are separate decisions.

Schedule off-host backups of the store before this stage. It has no other copy afterwards.

### 7. Smaller PostgreSQL

The store does not shrink PostgreSQL by itself. `sale_history` is 133 GB with 105 GB of indexes, and PostgreSQL is the largest user of memory.

1. Read item page history from the store. That removes most random reads of `sale_history`.
2. Lower `shared_buffers` from 8 GB in steps, comparing latency and hit rate (89% today) after each.
3. Then decide how much history PostgreSQL has to keep. It is the recovery source for sales, so this waits for proven off-host backups.
4. Run the whole stack in a 16 GiB limit, with the largest refresh, a merge and a worker replacement at the same time.

## Order of work

1. Merge and deploy the store changes with everything switched off.
2. Turn on capture (stage 2) before January 1. Done.
3. Import tool, install, certification from a copy, and alerts (gaps 3 to 6). Done.
4. Add the modes with ClickHouse to the end-to-end test, and the ignored tests to CI (gaps 1 and 2). Done, except for the remaining faults.
5. Load, compare and explain (stages 3 and 4, gap 7). Events are loaded, sales follow in two parts.

Every production step needs the owner's go-ahead when it is due. Before each one, note the current state, the exact change and the command that undoes it.
