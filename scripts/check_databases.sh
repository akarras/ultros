#!/usr/bin/env bash
# Runs the tests that need a real PostgreSQL or ClickHouse: delivery to the
# native store, restarts, the way back to ClickHouse, and the ClickHouse queries
# that the native store is compared with.
#
# Starts both in Docker. To use others, set ULTROS_PLUGIN_TEST_DATABASE_URL
# (user ultros_plugin, no password, loopback, database ultros_plugin_*) and
# CLICKHOUSE_URL, CLICKHOUSE_USER and CLICKHOUSE_PASSWORD. The tests insist on
# database names of their own, so they cannot hit a real one.
# THE TESTS DELETE DATA. Also needs psql, or ULTROS_PSQL pointing at one.
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/.."

containers=()
cleanup() {
    if [ "${#containers[@]}" -gt 0 ]; then docker rm --force --volumes "${containers[@]}" >/dev/null; fi
}
trap cleanup EXIT

port_of() { docker port "$1" "$2/tcp" | head -n 1 | sed 's/.*://'; }
wait_for() {
    local label=$1
    shift
    for _ in $(seq 120); do
        if "$@" >/dev/null 2>&1; then return; fi
        sleep 1
    done
    echo "$label did not start" >&2
    exit 1
}

if [ -z "${ULTROS_PLUGIN_TEST_DATABASE_URL:-}" ]; then
    postgres="ultros-check-pg-$$"
    containers+=("$postgres")
    docker run --detach --name "$postgres" --publish 127.0.0.1::5432 \
        --env POSTGRES_USER=ultros_plugin --env POSTGRES_DB=ultros_plugin_check \
        --env POSTGRES_HOST_AUTH_METHOD=trust \
        "${POSTGRES_IMAGE:-postgres:17-alpine}" -c fsync=off >/dev/null
    # Over TCP, because the setup phase of the image only listens on a socket.
    wait_for PostgreSQL docker exec "$postgres" \
        psql -h 127.0.0.1 -U ultros_plugin -d ultros_plugin_check -c 'SELECT 1'
    ULTROS_PLUGIN_TEST_DATABASE_URL="postgres://ultros_plugin@127.0.0.1:$(port_of "$postgres" 5432)/ultros_plugin_check"
fi
if [ -z "${CLICKHOUSE_URL:-}" ]; then
    clickhouse="ultros-check-ch-$$"
    containers+=("$clickhouse")
    export CLICKHOUSE_USER=ultros CLICKHOUSE_PASSWORD=check
    docker run --detach --name "$clickhouse" --publish 127.0.0.1::8123 \
        --env CLICKHOUSE_USER="$CLICKHOUSE_USER" --env CLICKHOUSE_PASSWORD="$CLICKHOUSE_PASSWORD" \
        --ulimit nofile=262144:262144 \
        "${CLICKHOUSE_IMAGE:-clickhouse/clickhouse-server:25.4}" >/dev/null
    CLICKHOUSE_URL="http://127.0.0.1:$(port_of "$clickhouse" 8123)"
    wait_for ClickHouse curl --fail --silent "$CLICKHOUSE_URL/ping"
fi
export ULTROS_PLUGIN_TEST_DATABASE_URL CLICKHOUSE_URL
export DATABASE_URL="$ULTROS_PLUGIN_TEST_DATABASE_URL"
clickhouse_sql() {
    curl --fail-with-body --silent --show-error "$CLICKHOUSE_URL" \
        --user "$CLICKHOUSE_USER:$CLICKHOUSE_PASSWORD" --data-binary "$1"
}

# The same packages and profile as check_tests.sh, so nothing is built twice.
export CARGO_PROFILE_TEST_DEBUG="${CARGO_PROFILE_TEST_DEBUG:-0}"
clickhouse_sql "CREATE DATABASE IF NOT EXISTS ultros_audit"
CLICKHOUSE_DATABASE=ultros_audit \
    cargo test --locked --workspace --exclude universalis --exclude ultros-client --lib --bins -- \
    --ignored --test-threads=1 \
    native_market:: native_sales:: sale_trim:: worker_lease:: clickhouse_outbox:: backfill:: recently_updated:: \
    sale_acceptance_is_idempotent unchanged_snapshots_skip multi_world_sale_history_reads

# Some ClickHouse tests look at whatever is for sale, so give them a month of 12
# items. Each sells half as often as the one before. The backfill test above has
# created the table to copy.
clickhouse_sql "CREATE DATABASE IF NOT EXISTS ultros_t12_check"
clickhouse_sql "CREATE TABLE IF NOT EXISTS ultros_t12_check.sales AS ultros_audit.sales"
clickhouse_sql "
INSERT INTO ultros_t12_check.sales
    (pg_id, sold_date, item_id, hq, world_id, price_per_item, quantity, buying_character_id)
SELECT 1000000 + rowNumberInAllBlocks(), now() - 60 - n * step, 100 + item, hq, world,
    1000 * item + n % 50, 1 + n % 5, 1 + n % 100
FROM (
    SELECT arrayJoin(range(1, 13)) AS item, arrayJoin([0, 1]) AS hq, arrayJoin([40, 63]) AS world,
        300 * toUInt32(pow(2, item)) AS step, arrayJoin(range(intDiv(30 * 86400, step))) AS n
)"

# These fixtures share tables, so one at a time. The workload test stays manual.
ULTROS_CH_INTEGRATION=1 CLICKHOUSE_DATABASE=ultros_t12_check \
    cargo test --locked -p ultros-clickhouse --tests --no-fail-fast -- --test-threads=1
