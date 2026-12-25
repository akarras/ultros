# Moving to a smaller server

Production needs a machine that is too big to rent. This plan gets the whole site onto an ordinary cloud server with 16 to 32 GB of memory. It builds on the [native store rollout](2026-12-23-native-store-rollout.md) and replaces its stages 6 and 7: ClickHouse is not switched off on the old server, it is left behind with it.

## What makes it big

Measured on December 24, 2026.

| Part | Memory it needs | Disk | On the new server |
| --- | --- | --- | --- |
| Worker and two web replicas | 3.1 GB | 0.6 GB | The same |
| PostgreSQL without `sale_history` | 2 GB, plus its cache | 16 GB, about 10 GB after a restore | The same |
| `sale_history` | Most of a 42 GB file cache, 83% of all reads | 255 GB, 2.0 billion rows | Recent sales only |
| ClickHouse | 3.5 GB, limit 24 GB | 46 GB, plus 18 GB of its own logs | Gone |
| Native store | Under 0.5 GB, plus its cache | About 40 GB (estimate) | New |

Accounts, lists, alerts and everything else that belongs to users is 14 MB.

- **Memory:** about 6 GB in use, and the rest is cache. 16 GB should do and 32 GB is comfortable. Not tested at that size yet.
- **Disk:** 160 GB is enough. `sale_history` shrinks to between 10 and 55 GB with 90 days of sales. The upper end is 200 sales for every item on every world, and most sell less.
- **CPU:** ClickHouse used more than half of the 5.5 cores that were busy.
- **Traffic:** 1.75 TB a month out, 0.6 TB in.

## Recent sales only

Pages show at most the 200 newest sales of an item. Everything older is read from the native store. PostgreSQL therefore keeps

- every sale of the last `ULTROS_SALE_HISTORY_DAYS` days, in case the store loses its latest ones, and
- the newest 200 sales of each item on each world, however old, so no page changes.

**Filling a new server.** `new-server-sql` writes exactly those rows from the store. The big table is never copied.

**Afterwards.** The worker looks for old sales once a week. It deletes a row only when the store has the same sale with the same fields, and reports any that the store lacks. It rests four times as long as it works.

**Repeated sales.** Universalis sends old sales again. PostgreSQL recognises them by looking for the row, so a removed one would look new. A board that may have lost sales ignores anything older than what it holds. `ultros_db_old_sales_ignored_total` counts them.

**This cannot be switched back.** The table `sale_retention` remembers that sales are missing, even when the setting is removed. Do not run a version from before this change on a trimmed database, because it would store repeated sales twice.

**Not for the old server.** Deleting almost two billion rows there would take very long and free no disk space. The worker refuses the setting while ClickHouse is written.

## Steps

| Step | Result | Public site |
| --- | --- | --- |
| 1. Back up user data off the server | User data is safe before anything changes | Unaffected |
| 2. Rollout stages 2 and 3: capture, load history | The store has everything and matches PostgreSQL | Short worker restarts |
| 3. Rollout stage 4: shadow | Differences are explained on real traffic | Unaffected |
| 4. Rehearse on the new server | Memory, disk and speed are measured at full size | Unaffected |
| 5. Move | The new server is live | Down while the last copy is made |
| 6. Watch, then retire the old server | | Unaffected |

Each production step still needs the owner's go-ahead.

The hardware gate of the rollout plan falls away. The store is compared with PostgreSQL row for row before it leaves, and every file is checked again on arrival.

### 1. Back up user data

Do this first, and every day until the move. It takes seconds, because the market tables stay out. Run it from another machine and keep the file private: it has sessions and notification addresses.

```bash
ssh <server> 'docker exec postgres sh -c "pg_dump -U \"\$POSTGRES_USER\" -Fc ultros \
  --exclude-table-data=sale_history --exclude-table-data=recent_sale_history \
  --exclude-table-data=active_listing --exclude-table-data=retainer \
  --exclude-table-data=listing_last_updated --exclude-table-data=\"listing_board_*\" \
  --exclude-table-data=unknown_final_fantasy_character --exclude-table-data=\"*_outbox\""' \
  > ultros-users-$(date +%F).dump
```

Retainers that users own point to rows of `retainer`. Those names are public and come back from Universalis, but a full restore needs the larger dump of step 4.

### 4. Rehearse

Use a copy of the store and a dump, while the old server carries on. The new worker reads the live market feed like any other, and nothing points at it.

1. Set up the server: the compose file without ClickHouse, PostgreSQL on the private network only, a firewall that also covers ports Docker publishes, and swap. The store needs a local disk or an attached volume, not a network share: NFS keeps files that were deleted while a query still reads them.
2. On the old server, stop the worker, run `copy-store`, dump PostgreSQL and start the worker again. The store and the dump have to belong together. The dump leaves out `sale_history` only:

   ```bash
   pg_dump -U <user> -Fc --exclude-table-data=sale_history ultros > ultros.dump
   ```

3. `backup` the copy, send both across, and `restore` it there. Both tools check every file.
4. Restore the dump in two parts, with the sales in between, so that indexes are built once:

   ```bash
   pg_restore -U <user> -d ultros --section=pre-data --section=data ultros.dump
   ultros-store-import new-server-sql --store-dir <store> --days 90 | psql -Xq -U <user> -d ultros
   pg_restore -U <user> -d ultros --section=post-data -j 4 ultros.dump
   ```

   `new-server-sql` also retires ClickHouse in this database. Do not use `analytics-stop-clickhouse.sql` here. It is for a server that may go back, and refuses the few deliveries that a live dump always has waiting.

5. Start with `ULTROS_ANALYTICS_BACKEND=native`, `ULTROS_CLICKHOUSE_WRITES=off` and `ULTROS_SALE_HISTORY_DAYS=90`.
6. **Leave the `bot` role off**: `ULTROS_ROLES=ingest,market` for the worker. That role sends alerts, and users would get each one twice.
7. Run it for at least a week. Compare pages with the public site, and measure memory, disk growth, refresh times and a worker replacement.

### 5. Move

The same steps with fresh copies, and the public site in between. How long that takes is measured in step 4.

1. Stop the rehearsal and delete its database and store.
2. Stop the worker and the web replicas on the old server, and keep Watchtower from starting them. From here nothing new is saved.
3. Copy, restore and fill, as above.
4. Start the new server, now with the `bot` role. Check it before anyone sees it.
5. Point the reverse proxy or DNS at it. Catch-up fetches the sales that were missed.

**Undo.** Point back at the old server and start it. It has everything up to step 2, and its own catch-up fetches the market since then. Lists and alerts that users changed in the meantime are only on the new server, so decide quickly, or bring back a dump of the user tables.

### 6. Afterwards

- Back up both PostgreSQL and the store to another place every night, and keep the two of one night together. The store has the only copy of old sales. `copy-store` needs the worker stopped for a few seconds, and `backup` can then read the copy. The dump has to start before the worker does.
- Restore one of those backups before the old server is erased.
- Keep the old server switched off but intact for a month.

### Restoring

| Lost | Restore | What is gone |
| --- | --- | --- |
| The store | The latest store, then bring it up to date as below | Listing and floor changes since that backup |
| PostgreSQL | Both, from the same night | Everything users changed since then. The worker fetches missed sales as far back as Universalis has them |
| Both | The same | The same |

Never put an older database beside a newer store. The worker refuses the pair, because PostgreSQL would number new sales like ones that the store already has.

The worker also refuses a store that is behind PostgreSQL. If nothing else is wrong with it:

```bash
ultros-store-import catch-up-sql --store-dir <store> | psql -Xq -U <user> -d ultros
```

- **Sales:** PostgreSQL still has them. The script queues the ones that the store lacks, and the worker delivers them when it starts. It refuses if there are more than PostgreSQL ever delivered, and warns if there are fewer.
- **Listing and floor changes** were only in the store. The command records the time since the backup as a gap. Statistics over a fixed period stay empty until the gap is no longer in it, and charts begin after the gap.
- **It records a gap every time**, so use it only after a restore. It reads the whole store, as `new-server-sql` does.

## Still to do

- Test the whole stack at full size inside the memory limit, in step 4.
- A nightly backup job for the new server, with an alert when it fails.
- Decide where the error tracker and the reverse proxy run.
