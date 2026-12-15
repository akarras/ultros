#!/usr/bin/env python3
"""Apply verified append-only history to a quiescent, isolated ClickHouse restore.

Sales retain their source timestamps and buyer names via analytics-restore-clickhouse.sql.
A failed import leaves a guard in place. Restore a fresh copy for another attempt.
"""
import argparse
import hashlib
import json
from pathlib import Path
import re
import subprocess

TABLES = ("listing_events", "sale_receipts", "floor_changes", "floor_anchors")


def replay(directory, database, verifier, client):
    if not re.fullmatch(r"[A-Za-z_][A-Za-z0-9_]*", database):
        raise ValueError("invalid destination database")
    subprocess.run([verifier, "verify-delta", "--input", directory], check=True)
    data = (directory / "manifest.json").read_bytes()
    manifest = json.loads(data)
    digest = hashlib.sha256(data).hexdigest()

    def execute(sql, source=None):
        result = subprocess.run(
            [*client, "--database", database, "--query", sql],
            stdin=source if source is not None else subprocess.DEVNULL,
            stdout=subprocess.PIPE,
            check=True,
        )
        return result.stdout.decode().strip()

    if execute("SELECT currentDatabase()") != database:
        raise RuntimeError("unexpected destination")

    def counts():
        return {t: int(execute(f"SELECT count() FROM {t}")) for t in TABLES}

    before = counts()
    # The target is a one-use copy. The permanent, atomic fence MUST precede
    # the first insert. A lost response cannot safely be retried on MergeTree.
    execute("CREATE TABLE _ultros_delta_replay "
            "(manifest_sha256 FixedString(64), completed UInt8) ENGINE=TinyLog")
    execute(f"INSERT INTO _ultros_delta_replay VALUES ('{digest}', 0)")
    for table in TABLES:
        file = table + ".jsonl"
        if manifest["files"][file]["rows"] != 0:
            with (directory / file).open("rb") as source:
                execute(f"INSERT INTO {table} FORMAT JSONEachRow", source)
    after = counts()
    for table in TABLES:
        if after[table] != before[table] + manifest["files"][table + ".jsonl"]["rows"]:
            raise RuntimeError(f"{table} changed during replay or lost rows")
    execute(f"INSERT INTO _ultros_delta_replay VALUES ('{digest}', 1)")
    print(json.dumps({"manifest_sha256": digest, "before": before, "after": after}))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--input", type=Path, required=True)
    parser.add_argument("--restore-database", required=True,
                        help="database in the private restored instance, never a serving database")
    parser.add_argument("--verifier", default="ultros-store-import")
    parser.add_argument("--client", nargs=argparse.REMAINDER,
                        help="client command (last option), e.g. clickhouse-client --config-file ...")
    args = parser.parse_args()
    replay(args.input, args.restore_database, args.verifier, args.client or ["clickhouse-client"])


if __name__ == "__main__":
    main()
