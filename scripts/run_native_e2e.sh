#!/usr/bin/env bash
# Runs the whole site through the move from ClickHouse to the native store.
# See docs/native-store-e2e.md for what it proves.
#
#   ./scripts/run_native_e2e.sh           both scenarios
#   ./scripts/run_native_e2e.sh absent    the native store, with no ClickHouse
#   ./scripts/run_native_e2e.sh modes     every mode beside a real ClickHouse
#
# Needs Node 22.24 or newer, and Docker for the databases. Without Docker, set
# POSTGRES_BIN and CLICKHOUSE_BIN. The second scenario needs Python 3.11.
#
# Env:
#   SKIP_BUILD      1 to test the binaries already in target/debug
#   KEEP            1 to leave everything running at the end, for example to point
#                   the browser suite on. Build target/site first with
#                   `cargo leptos build --frontend-only`, or pages stay static.
#   POSTGRES_IMAGE, CLICKHOUSE_IMAGE  default postgres:17-alpine and
#                   clickhouse/clickhouse-server:25.4
#   POSTGRES_BIN    directory of a local psql, initdb and postgres
#   CLICKHOUSE_BIN  a local clickhouse program
#   ULTROS_BIN, IMPORT_BIN, SITE_DIR  test something other than target/

set -euo pipefail

cd "$(git rev-parse --show-toplevel)"

if [ "${SKIP_BUILD:-0}" != "1" ]; then
    # Debug info makes the server too large for one Windows debug file, and
    # nothing here reads it.
    CARGO_PROFILE_DEV_DEBUG=0 LEPTOS_OUTPUT_NAME=ultros \
        cargo build -p ultros -p ultros-store --bin ultros --bin ultros-store-import
fi

if [ ! -d integration/node_modules/ws ] || [ ! -d integration/node_modules/bson ]; then
    # The market feed stand-in needs two small packages, not the browser that
    # Puppeteer's install script downloads.
    npm --prefix integration ci --ignore-scripts
fi

case "${1:-all}" in
    absent) exec node integration/native-store.cjs ;;
    modes) exec node integration/native-store-modes.cjs ;;
    all)
        node integration/native-store.cjs
        node integration/native-store-modes.cjs
        ;;
    *)
        echo "unknown scenario $1, expected absent or modes" >&2
        exit 2
        ;;
esac
