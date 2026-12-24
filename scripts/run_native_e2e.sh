#!/usr/bin/env bash
# Runs the whole site on the native store with ClickHouse absent.
# See docs/native-store-e2e.md for what it proves.
#
# Needs Node 22.24 or newer and Docker for PostgreSQL. Without Docker, point
# POSTGRES_BIN at the directory of a local psql, initdb and postgres.
#
# Env:
#   SKIP_BUILD      1 to test the binaries already in target/debug
#   KEEP            1 to leave the site running afterwards, to browse or to run
#                   the browser suite on. Build target/site first with
#                   `cargo leptos build --frontend-only`, or pages stay static.
#   POSTGRES_IMAGE  default postgres:17-alpine
#   POSTGRES_BIN    use these programs instead of Docker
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

exec node integration/native-store.cjs
