#!/usr/bin/env python3
"""Export private ClickHouse observations as restartable, checksummed Parquet.

Run against a frozen copy when possible. Live exports require a settled upper
bound and independent reconciliation. No writes, temporary tables or DDL on
the server. The client reads SQL on stdin, so an SSH command works too.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess
import time

# Timestamp, first ORDER BY column, partition, projection. Retain raw identities
# for matching, but never export buyer names, account data or arbitrary columns.
EVENTS = {
    "floor_anchors": ("anchored_at", "world_id", False,
        "toUnixTimestamp(anchored_at) AS anchored_at_unix, world_id"),
    "floor_changes": ("event_time", "item_id", True,
        "toUnixTimestamp(event_time) AS observed_at, item_id, hq, world_id, "
        "price_per_unit, toUInt8(reason) AS reason_code"),
    "sale_receipts": ("received_at", "world_id", True,
        "pg_id, toUnixTimestamp(received_at) AS received_at_unix, "
        "toUnixTimestamp(sold_at) AS sold_at_unix, item_id, hq, world_id, "
        "price_per_unit, quantity"),
    "listing_events": ("event_time", "item_id", True,
        "toUnixTimestamp(event_time) AS observed_at, toUInt8(kind) AS kind_code, "
        "toUInt8(source) AS source_code, item_id, hq, world_id, listing_id, "
        "pg_listing_id, retainer_id, price_per_unit, quantity, prev_price, "
        "prev_quantity, toUnixTimestamp(reviewed_at) AS reviewed_at_unix"),
}
VERSION = 1


def save(path, value):
    scratch = path.with_suffix(".json.partial")
    with scratch.open("w", encoding="utf8") as out:
        json.dump(value, out, indent=2)
        out.flush()
        os.fsync(out.fileno())
    scratch.replace(path)


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


class Export:
    def __init__(self, root, client, start, end, rate):
        if not 0 <= start < end <= min(int(time.time()), 2**32 - 1):
            raise ValueError("supply a nonempty, elapsed UTC interval in seconds")
        if rate <= 0:
            raise ValueError("rate must be positive")
        self.root = Path(root)
        self.root.mkdir(mode=0o700, parents=True, exist_ok=True)
        self.client = client + [
            "--readonly", "1", "--max_threads", "1", "--max_execution_time", "180",
            "--max_memory_usage", "536870912", "--output_format_parquet_compression_method", "zstd",
            "--output_format_parquet_row_group_size", "65536",
        ]
        self.start, self.end = start, end
        self.rate = rate * 1024 * 1024

    def query(self, sql):
        return subprocess.check_output(self.client, input=(sql + "\n").encode(),
                                       timeout=195).decode("ascii").splitlines()

    def predicate(self, table):
        column = EVENTS[table][0]
        return f"{column} >= toDateTime({self.start}, 'UTC') AND {column} < toDateTime({self.end}, 'UTC')"

    def plan(self):
        chunks = []
        for table, (_, key, monthly, _) in EVENTS.items():
            # Size ranges around the leading sort column. Observations with
            # equal keys stay together, including legitimate same-second moves.
            part = "_partition_id" if monthly else "'all'"
            divisor = 250 if key == "item_id" else 1
            sql = (f"SELECT {part}, intDiv({key}, {divisor}), count() FROM {table} "
                   f"WHERE {self.predicate(table)} GROUP BY 1,2 ORDER BY 1,2 FORMAT TSV")
            for line in self.query(sql):
                partition, bucket, count = line.split("\t")
                if not (partition == "all" or (len(partition) == 6 and partition.isdigit())):
                    raise ValueError("unrecognized event partition")
                lo = int(bucket) * divisor
                if lo < 0:
                    raise ValueError("invalid negative event key")
                if (not chunks or chunks[-1]["table"] != table
                        or chunks[-1]["partition"] != partition
                        or chunks[-1]["rows"] + int(count) > 2_000_000):
                    chunks.append(dict(table=table, partition=partition, lo=lo, rows=0))
                chunks[-1].update(hi=lo + divisor, rows=chunks[-1]["rows"] + int(count))
        return dict(version=VERSION, start=self.start, end=self.end, chunks=chunks)

    def write(self, chunk, name):
        table = chunk["table"]
        _, key, monthly, fields = EVENTS[table]
        where = self.predicate(table)
        if monthly:
            partition = chunk["partition"]
            if len(partition) != 6 or not partition.isdigit():
                raise ValueError("invalid partition")
            where += f" AND _partition_id = '{partition}'"
        where += f" AND {key} >= {int(chunk['lo'])} AND {key} < {int(chunk['hi'])}"
        sql = f"SELECT {fields} FROM {table} WHERE {where} FORMAT Parquet\n"
        final = self.root / name
        scratch = final.with_suffix(".parquet.partial")
        start = time.monotonic()
        size = 0
        with scratch.open("wb") as out, subprocess.Popen(
                self.client, stdin=subprocess.PIPE, stdout=subprocess.PIPE) as proc:
            try:
                proc.stdin.write(sql.encode())
                proc.stdin.close()
                while buf := proc.stdout.read(131072):
                    out.write(buf)
                    size += len(buf)
                    time.sleep(max(0, size / self.rate - (time.monotonic() - start)))
                if proc.wait(timeout=20) != 0:
                    raise RuntimeError(f"client failed on {name}")
            finally:
                if proc.poll() is None:
                    proc.kill()
            out.flush()
            os.fsync(out.fileno())
        with scratch.open("rb") as stream:
            if size < 12 or stream.read(4) != b"PAR1":
                raise RuntimeError(f"invalid response for {name}")
            stream.seek(-4, os.SEEK_END)
            if stream.read(4) != b"PAR1":
                raise RuntimeError(f"incomplete response for {name}")
        scratch.replace(final)
        return dict(**chunk, name=name, bytes=size, sha256=digest(final))

    def run(self, before_copy=lambda: None):
        plan_path = self.root / "plan.json"
        if not plan_path.exists():
            save(plan_path, self.plan())
        plan = json.loads(plan_path.read_text(encoding="utf8"))
        if (plan["version"], plan["start"], plan["end"]) != (VERSION, self.start, self.end):
            raise ValueError("existing export has different boundaries")
        if not plan["chunks"]:
            raise ValueError("no observations found")
        complete = []
        for i, chunk in enumerate(plan["chunks"]):
            name = f"{chunk['table']}-{i:06}.parquet"
            path = self.root / name
            sidecar = path.with_suffix(".json")
            if sidecar.exists():
                entry = json.loads(sidecar.read_text(encoding="utf8"))
                if (entry.get("name") != name or any(entry.get(k) != v for k, v in chunk.items())
                        or path.stat().st_size != entry["bytes"] or digest(path) != entry["sha256"]):
                    raise RuntimeError(f"checkpoint verification failed on {name}")
            else:
                before_copy()
                entry = self.write(chunk, name)
                save(sidecar, entry)
                print(f"{i+1}/{len(plan['chunks'])} {name} {entry['rows']} expected rows "
                      f"{entry['bytes']} bytes", flush=True)
            complete.append(entry)
        # Catch inserts into previously empty ranges and expiry during export.
        if plan != self.plan():
            raise RuntimeError("source counts changed, choose a new settled export")
        save(self.root / "manifest.json", dict(plan, chunks=complete))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", required=True, type=Path)
    parser.add_argument("--start", default=0, type=int)
    parser.add_argument("--end", required=True, type=int)
    parser.add_argument("--mib-per-second", default=2, type=int)
    parser.add_argument("--client", nargs=argparse.REMAINDER,
                        help="client command (last option), e.g. clickhouse-client --database ultros")
    args = parser.parse_args()
    os.umask(0o077)
    Export(args.output, args.client or ["clickhouse-client", "--database", "ultros"],
           args.start, args.end, args.mib_per_second).run()


if __name__ == "__main__":
    main()
