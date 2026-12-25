# Analyzer recent-sales projection

A cold analyzer boot used to rank the entire `sale_history` table to keep six
sales per item, world, and quality. `recent_sale_history` holds those samples
explicitly. Once seeded, the six-sample startup query is a plain scan of the
compact table; it never ranks historical sales. Smaller requested limits rank
only the compact table. Requests above the retained limit use the legacy query.
The analyzer and projection share `RECENT_SALE_LIMIT` (currently six).

Each accepted sale is inserted into the projection and trimmed under the same
board lock and PostgreSQL transaction as its source sale and ingest marker.
Retries do not add samples twice. Trimming orders by sale date, then source ID,
so timestamp ties retain exactly six deterministic samples. Historical source
sales are retained unchanged. The projection does not depend on a time cutoff:
a quiet market's last sale from years ago still belongs in it.

## Rollout and seeding

The migration creates empty projection and progress tables. It does not scan
`sale_history`, add a historical index, or run a backfill at application startup.
Until the progress row is complete, cold boots retain the legacy query and log
that the projection needs seeding. Existing analyzer disk snapshots still work.

1. Deploy the migration and **all sale-writing instances** from this version.
   Wait for older binaries and their in-flight transactions to stop. An old
   writer does not maintain the projection; leaving one running during or after
   backfill can leave sales behind the cursor unprojected. Include any other
   importer that writes source sales directly in this requirement.
2. Build the maintenance tool: `cargo build --release -p ultros-db --bin recent_sales_backfill`.
   It needs no game-data packs. Build it against the same glibc as the host it
   runs on (for example in a `rust:bookworm` container); a binary built on a
   newer distribution will not start on an older one.
3. Export the intended `DATABASE_URL` in the operator environment. The tool does
   not load `.env`, run migrations, initialize the app, or fetch game data.
4. Inspect progress: `target/release/recent_sales_backfill --status`.
5. Seed in one pass: `target/release/recent_sales_backfill --single-pass`.
   Stop when the JSON status reports `"complete":true`.

### Single pass (initial seed)

`--single-pass` runs the analyzer's own legacy ranking once, as a parallel
sequential scan, into a temporary table. It merges that table into the projection
without overwriting live rows, then trims each world back to the six newest
samples per board with the writer's own ordering (`sold_date DESC, pg_id DESC`).
Before marking the projection complete, it checks two things: no board holds
more than six rows, and a random sample of boards (`--verify-sample`, default
300) matches the newest six sales the board index returns. If either check
fails, it stops and leaves the projection incomplete.

It is safe while sale writers run. Sales committed before the scan's snapshot
are in the ranking. Sales committed after it were projected by their own
transaction. Interleaving can only leave extra rows, which the trim removes.
Each world's trim uses a short `lock_timeout`, below PostgreSQL's
`deadlock_timeout`, so on contention the trim retries instead of a writer's
sale transaction failing. Concurrent seeds are refused by an advisory lock.

Production reference (2026-11): about 2B `sale_history` rows took about 32
minutes with 6 workers and 256 MiB `work_mem`. The sort spills tens of GiB to
`pgsql_tmp`, so check free disk first. Run it after the analyzer has finished
priming. Its legacy boot query is the same full scan, and two at once double
the I/O. Tune with `--work-mem-mb` and `--parallel-workers`. A failure exits
with code 2. Rerunning is safe: the merge and the trim are idempotent.

### Per-board batches (small repairs only)

Without `--single-pass`, the tool runs bounded per-board attempts:
`target/release/recent_sales_backfill --max-boards 1000 --statement-timeout-ms 10000`.
Each run resumes from the last committed `(item, world)` cursor. Interrupting a
run is safe. **Do not use this mode for an initial seed.** Each board is
looked up through the index once per quality. For an item that can never be
HQ (shards, crystals, materia), the HQ lookup finds no row and walks the
board's whole history. At production size that adds up to days of random
reads: in 2026-11 it advanced about 40 boards in six minutes before timing out.

The command defaults to 1,000 board attempts and ten seconds per SQL statement within each attempt,
with one pooled connection. A timeout or other failure exits with code 2; rerun
to resume committed progress. For a particularly large board, raise the timeout
explicitly (maximum 300,000 ms). Read the PostgreSQL logs when a board
repeatedly fails. Neither mode prints connection strings or raw DB errors.

The existing `(sold_item_id, world_id, sold_date DESC)` index supports cursor
seeks and per-quality `ORDER BY sold_date DESC,id DESC LIMIT 6` reads. Historical
reads finish before the board's write lock is taken. Their results merge with
any newer live samples, and the cursor advances in the same transaction as the
merge. Competing operators use a compare-and-swap on the cursor; losing attempts
roll back and count toward the command's finite attempt budget. Lock waits and
queries have transaction-local PostgreSQL deadlines, including before the board
lock is acquired. Only one connection is held at a time.

After completion, newly appearing boards are projected by the writer even if
their keys sort behind the cursor. No recurring full-history rebuild is needed.
This change does not make the analyzer event bus durable or change its snapshot
restore policy.

## Maintenance and verification

The runtime source-sales path is append-only. If an operator deletes or edits
historical sales, or bulk-loads history without the transaction helper, the
projection must be rebuilt as part of that operation. Stop maintenance commands,
mark the progress row incomplete **before** changing source/projection rows, and
stop or restart analyzers that might be loading it. Clear the projection, set
both cursor columns to NULL, keep `complete=FALSE`, then run the seed command
again with all writers upgraded. Do not reset progress while another backfill
is running. A change to the retained limit also needs an explicit projection
migration/rebuild; a mismatched retention value keeps the reader on its legacy
fallback and prevents the maintenance tool from claiming completion.

On a server that keeps [recent sales only](superpowers/plans/2026-12-24-smaller-server.md#recent-sales-only),
`sale_history` has the newest 200 sales of a board across both qualities. A
rebuild there can miss high-quality sales that were older than that. Restore the
projection from a backup instead.

For a binary rollback, deploy writers that no longer reference the projection
before dropping its tables. Keep the projection when a rollback is temporary;
re-seed before trusting it again if any old writer has run.

The explicitly opted-in PostgreSQL regression covers old quiet sales, quality
separation, timestamp ties, live writes during a staged seed, cursor resumption,
competing attempts, marker rollback, deadline-limited lock contention, and a
one-connection maintenance pool. Its ready-read EXPLAIN is a scan of
`recent_sale_history` with no historical relation or WindowAgg. This verifies the
query shape on a disposable fixture, not production latency or backfill duration.

```sh
ULTROS_PLUGIN_TEST_DATABASE_URL=postgres://ultros_plugin@127.0.0.1:PORT/ultros_plugin_projection_fixture \
  cargo test -p ultros-db projection_backfill_resume -- --ignored --nocapture
```

Use a dedicated disposable database: this test clears projection state and its
world-30001 source fixtures. The fixture helper refuses remote or non-test URLs.
