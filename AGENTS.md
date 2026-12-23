# Agent Instructions

This repository enforces strict CI checks. Before committing any code, you **must** run the `check_ci.sh` script located in the root directory.

## Instructions

1.  **Run `./check_ci.sh`** after making changes.
2.  **Fix any errors** reported by the script.
    - If `cargo fmt` fails, run `cargo fmt --all` to fix formatting automatically.
    - If `cargo clippy` fails, address the warnings/errors in your code.
3.  **Do not commit** until `./check_ci.sh` passes successfully.

Failure to follow these steps will result in CI failures.

Note on feature-gated code: `xiv-gen`'s `csv_to_rkyv` module is behind the
non-default `csv_to_rkyv` feature, so plain `cargo test -p xiv-gen` does not
exercise it. `check_ci.sh` explicitly lints and tests this feature and runs
workspace library/binary unit tests through `scripts/check_tests.sh`. The six
Universalis live API smoke tests and existing ignored database tests remain
separate from this deterministic gate. The browser-only `ultros-client` is
excluded from native tests to keep SSR and hydration features separate; all
`ultros-app` SSR tests still run. Validate the client with `cargo leptos build`.
GitHub Actions also runs the local
JavaScript regression tests and a dependency security audit.

## Game-data updates include Dalamud compatibility

Whenever updating game-data pins or regenerating packs under `data/`, also
check the official stable Dalamud release and client structs. Required
Dalamud SDK/API, reference, or reader compatibility changes are explicitly
in scope for that game-data update; do not defer them as unrelated dependency
work. Do not regenerate the packs solely to run this check.

Run `plugins/dalamud/check-updates.ps1` on Windows. Use
`-DownloadReferences -ReferenceDirectory <empty-directory>` for fresh stable
references, then run `plugins/dalamud/build-plugin.ps1 -Configuration Release
-StageOnly -DalamudHome <that-directory>`. The `Dalamud` GitHub workflow does
this on game-data and plugin changes, including managed/native regression
checks. A new stable API fails with migration guidance. Record the checked
Dalamud version, client-struct hash and build result in the update's validation.
In-game testing remains a separate check; keep unverified readers disabled
and never replace only `capture-compatibility.json` to bypass a mismatch.

## Shipping a user-visible feature? Add a changelog entry

When a change alters something a player would notice — a new tool, a new
filter, a redesigned page, a bug that was visibly broken and now isn't — add
a new `YYYY-MM-DD-description.json` file to `ultros-changelog/changes/`.
Each change gets its own file, even when several ship on the same day.
Follow `ultros-changelog/README.md`: choose a category (`features`,
`improvements`, or `bug_fixes`) and importance (`high`, `medium`, or `low`).
The crate's `build.rs` generates the static entry list; do not edit a shared
array or generated output. Write the blurb for a player ("Get pinged when an
item crosses the price you set"), not for a reviewer.

The bar is "would a player want to be told about this?", not "did the UI
change?". The changelog is a what's-new feed — it lights up a badge in the
sidebar, so every entry spends a little of the player's attention. Only add
one for an interesting or new feature, or a bug fix a player would have
felt. Do **not** add one for refactors, dependency bumps, CI work, copy
tweaks, spacing/colour polish, ad-unit sizing, or anything else where the
honest blurb would be "we moved some pixels". If you're unsure, leave it out
— a missing entry costs nothing, a noise entry trains players to ignore the
badge.

## Git hooks (optional but recommended)

Tracked hooks live under `scripts/hooks/`. One-time install:

```bash
./scripts/install-hooks.sh
```

This sets `core.hooksPath=scripts/hooks` (per-repo, not global) and gives you:

- **pre-commit** → `cargo fmt --all -- --check` (fast; catches the #1 CI failure)
- **pre-push** → `./check_ci.sh` (fmt + clippy + Rust regression tests)

Bypass once with `--no-verify`. Uninstall via `git config --unset core.hooksPath`.

## E2E (Puppeteer)

`integration/` contains a Puppeteer harness. The runner ([integration/runner.cjs](integration/runner.cjs)) visits a curated route list at desktop and mobile breakpoints, screenshots them, asserts on title tags and body content, and fails if any page logs `console.error` or a `pageerror`. A separate [integration/login.cjs](integration/login.cjs) exercises the test-auth login flow end-to-end.

### Driver

```bash
./scripts/run_e2e.sh
```

Default behavior: pick a free port, `cargo leptos build`, spawn `cargo leptos serve` on that port (`PORT`, `LEPTOS_SITE_ADDR`, and `HOSTNAME` all set accordingly), poll `/` for readiness, run the Puppeteer suite against the spawned server, then tear it down. Screenshots in `integration/artifacts/`; server log at `/tmp/ultros-e2e-server.log`.

Knobs:

| Env | Effect |
|---|---|
| `REUSE_SERVER=1` | Don't spawn — reuse a server already on `$BASE_URL` (default `http://127.0.0.1:8080`). Faster, but tests whatever build is up. **Do not use in multi-worktree setups** unless you're sure of which branch the existing server is from. |
| `E2E_PORT=N` | Pin to a specific port instead of a random one. |
| `LEPTOS_FEATURES="test-auth"` | Build with the `test-auth` cargo feature; enables `/test/login` and triggers the login-flow test. |
| `SKIP_BUILD=1` | Skip `cargo leptos build` (assumes a previous build is fresh). |
| `E2E_BLOCK_EXTERNAL=1` | Chrome resolves only loopback, so ads, analytics and Google-hosted frames cannot load. Use it outside a network-less sandbox: with live network those third-party scripts log console errors on most routes that have nothing to do with the app. |
| `E2E_RELEASE=1` | Build and serve the release profile; use this for changes to routes gated by `debug_assertions`. |
| `STRICT_CONSOLE=0` | Suppress the console.error / pageerror failure mode. |
| `SKIP_ASSERTS=1` | Skip per-route content assertions (screenshot smoke only). |
| `CONSOLE_ALLOW="foo,bar"` | Extra substrings to allow-list in console errors. |

### Without ClickHouse

`./scripts/run_native_e2e.sh` runs a market worker and two web replicas on the native store, with a scratch PostgreSQL, a stand-in for Universalis and no ClickHouse. It checks every analytics endpoint and the main pages against a small synthetic market. Run it after changing `ultros-store`, `ultros/src/analytics` or an analytics endpoint. It needs Docker and takes about a minute once built. See [docs/native-store-e2e.md](docs/native-store-e2e.md).

### test-auth feature

Compile-time gated route `GET /test/login?user_id=...&username=...` that mints a session cookie + cache entry + DB row without any Discord round-trip. Defined in [ultros/src/web/oauth.rs](ultros/src/web/oauth.rs) under `#[cfg(feature = "test-auth")]` and registered in [ultros/src/web.rs](ultros/src/web.rs) via the `test_auth_routes()` helper. Prod Docker builds don't pass `--features test-auth`, so the route literally isn't in the binary.

To exercise login flow locally:

```bash
LEPTOS_FEATURES=test-auth ./scripts/run_e2e.sh
```

The same feature gate carries `POST /test/group/fixture`
([ultros/src/web/test_fixtures.rs](ultros/src/web/test_fixtures.rs)), which builds a
group in a state a browser test could not otherwise reach. Two of the three states
`/groups/:id` renders differently — Discord-mirrored and frozen — exist only behind a
live guild and the gateway's guild-removal handler, so without it the group page could
only ever be driven in its manual state. The route takes a group name and, optionally,
a `guild_id`, `discord_roles` (each with the members reconciliation should be pretended
to have found), and a `frozen_reason`; it reaches each state through the same `UltrosDb`
calls the Discord paths use, so the browser sees rows the real code would have written.

#### Seeing the signed-in pages with data on them

A fresh `/test/login` account owns nothing, so every private page is an empty state.
`GET /test/demo` ([ultros/src/web/demo_account.rs](ultros/src/web/demo_account.rs), the
cast in [demo_account/cast.rs](ultros/src/web/demo_account/cast.rs)) signs in as a
made-up player who has been trading for a month instead: seven retainers over two
worlds, some undercut, a month of gil history, six lists in different states, four
groups, nine alert rules and an inbox. Everything is written through the same
`UltrosDb` and service calls the site uses, and listings are priced against whatever
the local market says, so "undercut" stays true on any seeded database.

| Parameter | Meaning |
| --- | --- |
| `redirect=/profile/gil` | The page to land on. |
| `world=Gilgamesh` | The home world. Pick one with market data. |
| `keep=1` | Sign in without rebuilding the account. |

It rebuilds the account on every visit, writes public listings for its own retainers and
deletes them again, so it also refuses to run unless `ULTROS_TEST_MARKET_ISOLATION=true`.
Never point it at a database anybody uses. The tour below visits the private Topcoat
pages in both themes at desktop and phone size, and leaves screenshots in
`integration/artifacts/topcoat-demo/`:

```bash
BASE_URL=http://127.0.0.1:31882 npm --prefix integration run test:topcoat-demo
```

### Targeted probes

The runner only asserts on titles and body substrings, which can't see values that
hydration silently drops. [integration/jobset-card-hydration.cjs](integration/jobset-card-hydration.cjs)
covers that seam for the gear-set cards on `/items/jobset/<JOB>`: it reads the NQ/HQ
totals after a direct (SSR + hydrate) load and again after a client-side navigation to
the same route, and fails if they disagree. It needs market data to be meaningful but
passes rather than failing when there is none, so it's safe against an empty dev DB.

```bash
BASE_URL=http://127.0.0.1:8080 npm --prefix integration run test:jobset-card-hydration
```

[integration/group-detail.cjs](integration/group-detail.cjs) covers `/groups/:id` in all
three of its states, using the fixture route above for the two that need Discord. It
screenshots each into `integration/artifacts/group-detail/` and drives the suspense
boundaries the SSR tests cannot see: a role's member list, and the share modal's role
`<select>`, which re-suspends on its own whenever the chosen group changes. Positive SSR
assertions go against the response body; every "this control is not offered" assertion
goes against the hydrated DOM, because owner-only controls hang off the viewer resource
and are absent from the server's HTML either way. Needs `test-auth`, and runs from
`scripts/run_e2e.sh` alongside `groups.cjs` when that feature is on.

```bash
BASE_URL=http://127.0.0.1:8080 npm --prefix integration run test:group-detail
```

`JOBSET` (default `SAM`) and `WORLD` (default `Gilgamesh`) pick the route.

### Caveats

- Requires a populated `.env` (DATABASE_URL, DISCORD_*, KEY) — or those vars exported directly.
- Windows: process-group cleanup is best-effort; if `cargo leptos serve` lingers, kill it manually.

### Optional: Glitchtip / Sentry error reporting

Set `GLITCHTIP_DSN` to a Glitchtip (or Sentry) DSN to ship panics + `error!` tracing events with backtraces. Unset → no-op, no network calls. The DSN itself contains the project key so no other env vars are needed. Set `RUST_BACKTRACE=1` in the container so spawned-task panics include a stack trace.

**Browser (wasm) panics.** Production wasm is built with `panic = "immediate-abort"` + `-Zbuild-std` (env on the two wasm `RUN` lines in the Dockerfile, nowhere else): a panic runs no hook and formats no message — it executes the wasm `unreachable` instruction on the spot, and the browser's global onerror reports it to GlitchTip as `RuntimeError: unreachable in <top in_app fn>`. There is no panic message and no `Location` in prod; the stack IS the report. Its `wasm-function[N]` frames are symbolicated *in the browser*, not by GlitchTip: the Docker build runs wasm-opt with `-g`, then `wasm-symbols` (workspace crate) writes a `<module>.symbols` map (`function index:name` per line) beside each module — today just `ultros.wasm` — and strips the `name` section from the shipped module. Function indices are per-module, so `ultros-app/src/wasm_symbolicate.js` (in `beforeSend`) fetches one map per module a trace mentions and resolves each frame against its own. It fills in the Rust names, flags `ultros_*`/`xiv_gen*` frames `in_app`, and fingerprints traps by their top three frames (frame filenames change every deploy, so default grouping would fragment per release). `wasm-symbols` also demangles defensively: `cargo leptos build --split` would make cargo-leptos pass `--no-demangle` to wasm-bindgen, leaving raw `_RNv…` symbols in the name section (the split pilot was reverted in #1588, so this branch is currently inert). If a map fetch fails (stale tab after a deploy) the frames from that module are left alone and the event is sent as-is. **Local builds keep the panic hook**: dev and local release builds are not immediate-abort, so there the panic surfaces as a `RustWasmPanic` event with the message and `file:line` in `contexts.rust_panic.location`, and the browser console prints the message — that is the way to pin down a prod trap: reproduce it locally. Local `cargo leptos build --release` also produces a wasm *with* names, so browsers show them directly, no map needed.

### Optional: disable the Universalis websocket ingest

Set `ULTROS_DISABLE_UNIVERSALIS_WEBSOCKET=true` to start the server without subscribing to the Universalis market feed. Intended for QA/staging deploys that share one database and aren't exercising live market data: the websocket spawns a database write per inbound event, so turning it off drops the write churn several replicas otherwise pile onto that one Postgres.

**It is not a fix for connection-pool exhaustion.** The pool is sized by `POSTGRES_MAX_CONNECTIONS` / `POSTGRES_MIN_CONNECTIONS` (`ultros-db/src/lib.rs`), and a replica with the ingest off still opens connections up to that ceiling serving ordinary page traffic. This flag only makes instances quieter, it does not cap them.

### Running several instances against one Postgres

Budget the ceiling as `(server max_connections − headroom) / instances you run at once` — a stock Postgres allows 200, and `superuser_reserved_connections` holds a few of those back. Both knobs matter:

- `POSTGRES_MAX_CONNECTIONS` (default 50) is the ceiling.
- `POSTGRES_MIN_CONNECTIONS` (default 10, clamped to the ceiling) is the floor the pool claims eagerly at startup and holds whether or not it's used. `Migrator::up` needs headroom on top of it, so a ceiling of 15 against the default floor of 10 will not boot even with connections free on the box. Lower the floor when you're squeezing in extra instances.

Accepts `1`/`true`/`yes`/`on` (case-insensitive) to disable; unset, empty, `0`/`false`/`no`/`off` keep the ingest running, which is what production does. Any other value is treated as "disable" and logs a warning.

With it set, the app still fetches worlds/datacenters from Universalis at startup (nothing renders without them) and still serves whatever listings and sales are already in the database — they simply stop updating, so `ultros_world_ingest_staleness_seconds` will climb. On-demand refreshes (the periodic catch-up sweep in `item_update_service`, and manual sweeps) are unaffected.

The browser E2E is currently run locally only — not wired into GitHub Actions (the [native store test](docs/native-store-e2e.md) is). Run `./scripts/run_e2e.sh` before merging anything that touches routing, hydration, or the analyzer service.

## Cursor Cloud specific instructions

### Services overview

| Service | How to run | Notes |
|---------|-----------|-------|
| PostgreSQL | `sudo docker start ultros-dev` (pre-provisioned container) | Required. Runs on port 5432. |
| Ultros web app | `HOSTNAME=http://localhost:8080 cargo leptos serve` | Serves on `http://localhost:8080`. Compiles both server binary and WASM client. |

### Gotchas

- **`HOSTNAME` env var conflict**: The system sets `HOSTNAME=cursor`. The app reads `HOSTNAME` for OAuth redirect URLs and `dotenvy` will NOT override existing env vars. You **must** set `HOSTNAME=http://localhost:8080` explicitly when running the app (or `export HOSTNAME=http://localhost:8080` before running).
- **`KEY` env var**: The cookie encryption key must be at least 64 characters. The `.env` file has a sufficiently long value.
- **Discord bot panic**: With dummy `DISCORD_TOKEN`, the Discord bot task will panic on startup. This is expected and does not crash the web server (it runs on a spawned task).
- **`check_ci.sh` vs WASM build**: CI (`cargo clippy --all-targets`) only checks with the default `ssr` feature. The WASM/hydrate client build (via `cargo leptos serve`) may surface additional compile errors in `#[cfg(not(feature = "ssr"))]` code that clippy misses.
- **First-run initialization**: On first boot the app applies DB migrations and fetches FFXIV world/datacenter data from Universalis. This requires internet access.
- **Game data (LFS packs)**: FFXIV game data and icon assets come from pre-generated packs under `data/`, tracked via Git LFS. Run `git lfs install && git lfs pull` before building; no submodule init needed.
