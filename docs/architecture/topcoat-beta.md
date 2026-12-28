# Ultros Topcoat beta

See the [validation report](topcoat-validation.md) for the release recommendation, measured costs and gaps. The [route inventory](topcoat-routes.md) covers all 56 site patterns.

## Running a preview

Serve both renderers from the same Ultros binary and origin. Each web replica reads the rollout setting. The default is off. There is no hostname switch or separate OAuth callback.

| Web environment | New visitor | `TOPCOAT=1` | `TOPCOAT=0` |
| --- | --- | --- | --- |
| Unset, `off` or unknown | Classic | Classic | Classic |
| `ULTROS_TOPCOAT=cookie` | Classic | Beta | Classic |
| `ULTROS_TOPCOAT=1` (legacy alias for `cookie`) | Classic | Beta | Classic |

The [release console](topcoat-controls.md) adds optional aggregate measurements on the private metrics listener. Full feature parity requires a separate code review. Neither percentage assignment nor an A/A study can start in this build. Even after approval, automated releases require an explicit operator action.

Users in any supported language can join from **Settings → Labs → Topcoat beta**. The panel lists the current gaps, including advanced analyzer controls and offline conflict recovery. **Classic view** opens the current page in Classic. On an analyzer it carries the filters, sort and columns that Classic shares, using `advanced::url`. **Beta view** returns to the same item and market. **Leave beta** in the sidebar and **Return to classic Ultros** in Labs turn off Topcoat on this browser. Both directions use a same-origin HTML form and work without JavaScript. The redirect returns to `/settings#labs` and drops any `?full=1` override.

The form sets only the host-only `TOPCOAT` cookie for one year, path `/`, SameSite Lax, secure on HTTPS. `1` selects Topcoat, `0` selects classic. Multiple or invalid values select classic. Turning off the server gate hides the control and ignores the preference. Both renderers share the same account, world, theme, ad settings, local storage, IndexedDB and APIs. Changes to real accounts are real writes. This setting grants no permissions.

For a local build, use a disposable database and the usual development environment. Set the address and origin consistently. The server needs world metadata and the same LFS assets as a regular Ultros build.

```sh
export ULTROS_TOPCOAT=cookie
export ULTROS_ROLES=web,market
export ULTROS_DISABLE_UNIVERSALIS_WEBSOCKET=1
export PORT=31882 LEPTOS_SITE_ADDR=127.0.0.1:31882
export HOSTNAME=http://127.0.0.1:31882
cargo leptos build --bin-features test-auth,plugin-localhost
bash scripts/build_device_lists.sh target/site/pkg
ULTROS_PLUGIN_ENABLED=1 target/debug/ultros
```

In a second terminal, run the browser checks against that specific instance. The suite creates and edits disposable accounts and lists. Synthetic `test-auth` logins have a 15-minute verification window to accommodate slower development builds. They still require their cache entry and honor explicit revocation. Production logins keep the normal 60-second verification window.

```sh
BASE_URL=http://127.0.0.1:31882 REUSE_SERVER=1 E2E_TOPCOAT=1 TEST_COOKIE=1 TEST_AUTH=1 TEST_EDITORS=1 TEST_PLUGIN=1 TEST_DEVICE=1 E2E_BLOCK_EXTERNAL=1 ./scripts/run_e2e.sh
```

### Repeating the pricing checks

The [market example](../../ultros-clickhouse/examples/topcoat_market.rs) creates fresh PostgreSQL and ClickHouse databases for the analyzer, chart, basket and timing probes. Run it **before starting the local server**. Use disposable local services and credentials that can create a database in each. Pick the same unused name in both, with an `ultros_topcoat_` prefix and a suffix of lower-case letters, numbers or underscores. The example reads the exported variables directly. It accepts literal IPv4 loopback endpoints with explicit ports, rejects URL options and never drops or reuses a database. If one creation fails after the other succeeds, the first database remains for inspection.

```sh
export CLICKHOUSE_DATABASE=ultros_topcoat_compare
export DATABASE_URL="postgres://postgres@127.0.0.1:5432/$CLICKHOUSE_DATABASE"
export CLICKHOUSE_URL=http://127.0.0.1:8123 CLICKHOUSE_USER=default
cargo run --locked -p ultros-clickhouse --example topcoat_market
```

Adjust the local account and ports for the test services. Supply credentials through the local environment as needed. Start the preview above with the same database settings, `ULTROS_ROLES=web,market` and `ULTROS_DISABLE_UNIVERSALIS_WEBSOCKET=1`. The application still reads world metadata at startup. Wait for the market to load. In a second terminal, verify the port belongs to this build and run the signed-out matrix.

```sh
BASE_URL=http://127.0.0.1:31882 REUSE_SERVER=1 E2E_TOPCOAT=1 TEST_COOKIE=1 \
  TEST_PRICING=1 TEST_RANKINGS=1 TEST_SPARSE_WORLD=Adamantoise \
  E2E_BLOCK_EXTERNAL=1 ./scripts/run_e2e.sh
```

The [synthetic listings and sales](../../ultros-clickhouse/examples/topcoat_market/market.sql) give Gilgamesh a dense book, Faerie a second history, Cactuar some cheaper stacks, Adamantoise sparse materials and Bismarck a connected travel market. The loader runs the normal backfill and hourly, 1-, 7-, 30- and 90-day aggregations. The test data includes ties at page boundaries, a suspicious listing, missing sales, workshop inputs and a 13-sale sample for fractional daily rates. Use a fresh run for timing comparisons. Sales age with the wall clock. Retire the disposable services after testing.

`TEST_PRICING=1` checks recipe prices, on-hand costs and trade rankings. `TEST_RANKINGS=1` compares each virtualized row in classic with every page reached through the beta’s Next links. With the sparse world enabled, the full matrix covers 13 Blacksmith configurations, three Flip Finder scans and 27 other views. It includes strict price limits, fixed and rolling sale windows, numeric travel savings and required travel. The [comparison](../../integration/topcoat-rankings.cjs) checks item IDs, ordering and values after normalizing minus signs, blank NQ badges and the classic dash for flat trends. An elapsed-time projection for a thin market must fall between beta readings immediately before and after the classic scan.

### Shopping and account checks

For priced shopping comparisons, follow the [isolated market instructions](../qa/lists-priced-acceptance.md). Use an empty disposable market with `test-auth`, `ULTROS_TEST_MARKET_ISOLATION=true` and `ULTROS_TOPCOAT=cookie`. Run `BASE_URL=http://127.0.0.1:31882 E2E_BLOCK_EXTERNAL=1 npm --prefix integration run test:topcoat-priced-shopping` on its own. This creates and removes its own database offers for items 5056 and 5057. The regular ranking suite needs a different, populated market.

To look at the signed-in pages, build with `test-auth,plugin-localhost`, set `ULTROS_TEST_MARKET_ISOLATION=true` and open `/test/demo` on a disposable market. It signs in as a made-up player with retainers, sales, lists, groups and alerts ([parameters](../../AGENTS.md#seeing-the-signed-in-pages-with-data-on-them)). `BASE_URL=http://127.0.0.1:31882 npm --prefix integration run test:topcoat-demo` visits each private page as that player, fails on empty pages, sideways scrolling and script errors, and saves a screenshot of each. `PAGES='gil|alerts.*'`, `THEMES=dark`, `SIZES=phone`, `KEEP=1` and `FULL=1` narrow or widen a run.

For a local two-replica check, run the same test build on two loopback ports against the same backing services. Set `TEST_COLLABORATOR_PORT` to the second port to keep the owner on the first instance and all other users on the second in the access and collaboration suites. Each account stays on its own replica, even when opening another tab. Both ports need test authentication and the same beta setting.

Add `TEST_SELLER=<fixture user ID>` to exercise the signed-in seller with local retainer listings and private balance data. Use a fixture account only. To check gear prices on a seeded instance, run `BASE_URL=http://127.0.0.1:31882 npm --prefix integration run test:jobset-card-hydration -- --compare-topcoat`. This checks direct hydration, classic navigation and the beta’s server HTML against the same job and market. The [validation report](topcoat-validation.md#verification) describes these checks.

Run the ordinary suite (`E2E_BLOCK_EXTERNAL=1 ./scripts/run_e2e.sh`) on the standard build with the beta flag unset. The local `plugin-localhost` feature binds the debug listener to the loopback address in `HOSTNAME`. Keep both local-only features out of deployed binaries. For the ordinary client and server build use `cargo leptos build`. Before committing, run `./check_ci.sh` from the repository root. The beta tests block external requests, including real ad fills. They do not certify ad delivery.

## Rendering boundary

Axum handles authentication, rollout, locale, world bootstrap, writes and plugin isolation. After that boundary, the [Topcoat router](../../ultros/src/topcoat/routes.rs) matches the beta page, extracts its path parameters and runs the view. Both renderers use the same Leptos document and sidebar. Topcoat pages omit the Leptos hydration scripts, startup archive preload and serialized bootstrap object. Server HTML includes usable links, forms and pagination even with JavaScript disabled.

Use the [route inventory](topcoat-routes.md) to check every default route and its outstanding controls. All 56 patterns are covered there: 54 have a Topcoat view (plus native Topcoat HTTP 404 pages) and two old analyzer addresses issue HTTP 308 redirects.

The **Classic view** link uses `?full=1` for one visit. Unsupported filters and unsuccessful page preparation still use the original renderer. A failure after the first streamed bytes needs an inline retry because a renderer switch would then require a second navigation.

A signed-in list can stay in the beta when the server has already seen every operation in the browser’s saved copy. For an existing classic snapshot only, the browser uses the device WASM codec in a worker and checks against the authorized server version. List pickers batch up to 64 IDs per check. No local document bytes, hashes or client versions leave the browser during this check. The tab can reuse the result for an unchanged copy and server version. Unmerged classic operations, paused editor writes, missing proofs or a broken snapshot still open the original recovery editor. Device lists use the same local document format and separate WASM module for editing, planning a local project or explicitly transferring it. Keep its JavaScript, worker, WASM and versioned cache together. A build without the module keeps the original route. Guest alerts use the existing browser records. Private menus and writes recheck the viewer, and owner data stays out of shared caches.

Plug-in setup, pairing, approval and disconnect use isolated documents. No ads, analytics or third-party scripts belong on a consent screen. Only a language query is accepted there. Switch renderer through Settings before opening those links. Test with an unused local device request. Do not save screenshots of live pairing requests or approval codes.

**Appearance** starts from the `--tc-*` tokens at the top of [`workspace.css`](../../ultros/static/workspace.css). Every page opens with `.tc-title`: the name in the display face, its main actions and a gilt rule. A `.tc-deck` sentence under the name says what the page is for. Keep one filled button per view. Tables have hairlines and no box, stripes or per-row coin, and figures stay in tabular numerals. Panels are flat, so save a second surface for something that floats. Use `blank` from `blanks.rs` for a page with nothing to show yet: one reason and one next step. The display face is Marcellus, served from `workspace-display.woff2` under the SIL Open Font License with its text beside it. Use it for page titles, item names and short headlines, never for figures in a table or controls.

On narrow screens, **Flip Finder** and **Recipes** stay visible. **More tools** shows the other seven analyzers with a short explanation of each. Once you choose one, its name replaces **More tools**. Switching analyzers carries the selected world, including a world chosen for just this visit. The item and analyzer menus use native disclosures and work with scripts disabled.

Analyzer rows are short on a phone. The figure the table is ranked by sits beside the name, with two amounts such as **Buy** and **List at** below. `headline` and `in_brief` in [`analysis.rs`](../../ultros/src/topcoat/analysis.rs) choose them for each tool. Tap a row for the other figures, notes and **Add to list**. A row shows every column the reader picked in **Columns**. Dense, columns and exports are behind **Table**, on the same line as the count and the sort order. The number on **Filters** replaces the row of applied filters there, except for limits on other columns. Keep the first result on the first screen when adding a control above it. Without scripts the rows are full cards, because the details panel needs them.

**Saved views** is available on the nine analyzer tools, the item explorer and currency exchange. The beta saves the applied filters and columns on this device. A named view can stay on one market or follow the **Current world** when opened. A separate buying world in Flip Finder is kept in either case. Existing named views keep their saved market. A new named view starts on the first page and uses the reader’s current language. Beta records have a separate `ultros.topcoat.views.` prefix. Existing grid records have an **Open here** link as well as their original advanced-grid link. The server translates known columns, ordering, widths, filters, pricing and ranking. A classic Flip Finder path selects the selling world and its world filter selects where to buy. Opening a view never rewrites the old keys. A named view is separate from an automatic landing preference.

**Set as default** saves only the applied query in a tool-scoped `ultros_tc_view_<tool>` cookie. It follows the current world and language, starts on page one and leaves classic defaults intact. Shared links with explicit settings win. Clearing the beta choice restores the existing default or last view. A default applies across Item Explorer categories and currencies, so the originating category and balance are omitted. The job gear pages and currency directory ignore grid preferences. Named views can hold a larger query than the 3,500-byte cookie limit.

**Presets** exposes the same recommended reports as the original analyzers. **Dense** changes the row presentation on all eleven tables without altering filters, exports or pricing. The checkbox works without scripts. With scripts, the preference stays on this device in `ultros.topcoat.dense.v1`. On narrow screens the table scrolls in both directions and keeps item names and headings visible. A keyboard user can move focus through the sort links without losing the column behind the fixed names.

**Columns** lets players show, hide and reorder metrics. Select **Widths** to set a minimum of 60 to 800 pixels per selected column, including the item name. Leave a field blank for automatic sizing. **Reset all** clears manual widths. Apply the layout to keep the widths in a link or saved view. The dense table limits its pinned item name to leave space for prices on a narrow screen. An imported layout keeps its widths when selecting columns without scripts.

Choose **Resize on table** in the width editor to preview minimum widths beside the actual data. Drag a divider or focus it and use the arrow keys. Hold Shift for one-pixel steps. Delete resets a column to automatic sizing. Escape discards the preview. **Apply columns** uses the same form as the numeric fields. Phones offer the dividers in Dense mode. The preview code loads on request.

**Page navigation** follows the filtered row count. Quick picks stops at the end of the verified set of up to 200 trades. All trades continues through the entire result. With three or more pages, enter a page number and press Enter or **Go** to jump directly to it. The native form retains the active filters and sort on all nine analyzers, Item Explorer and Currency Exchange. Previous and Next return to the table even without JavaScript. Changing prices can still move a row between page requests.

**The whole ranking** follows the first page on analyzers. A prepared link can fetch [the board module](../../ultros/static/workspace-board.js) ahead of time. The ranking data waits until the player opens the tool. On a first visit, the browser can download the columns from `/market-beta/{tool}/board` alongside the controls, whether the page opens directly or in place. With `q`, `gf` or `source` filters the board first chooses which rows to request. Data Saver skips the module and data and uses the paged layout from first paint. Private stock, page-specific charts, blocked scripts and a failed request also keep the paged table.

The board takes over the existing table. Sorting, the filter boxes under the headings and scrolling then need no request. A box accepts `50k`, `>1.5m`, `10k-50k`, `<2d` or text. A plain amount is a maximum on costs and times and a minimum elsewhere. The address, links, forms and **Export all** follow the local view, so a reload or a shared link asks the server for the same one.

The scrolling table measures row height to reserve space for rows outside the visible range. A resize only redraws the rows if their height, range or layout changes. Phone cards add rows on request and skip measuring their heights. Browser find only sees rows in the document. **Find an item** searches the whole ranking as you type.

[The encoder](../../ultros/src/topcoat/analysis/board.rs) sends a number only when its format reproduces the server’s text exactly and sends the text otherwise. Repeated text is sent once. Keep `Format` and `FORMATS` in step when adding a unit. Rankings and first pages are held in memory by [a shelf](../../ultros/src/topcoat/shelf.rs) per market, filters, columns and crafter levels. A view is fresh for 45 seconds. For five minutes an older one is served while a single recalculation runs, so ages such as “2h” can lag by that much. Private stock is never kept. Each replica has its own shelf.

A bare Flip Finder address opens All trades with a 30% return, a 5,000 gil purchase and a sale in the past day, like Classic. Any parameter, including `page=1`, opts out.

**Export page** downloads the visible rows, calculation notes and item links from the snapshot in the browser. **Export all** requests one fresh calculation with the same filters and ranking. It includes every match in the beta result set, even if the download starts on a later page. Live prices can change between the page view and the download. A hidden column can still control a filter or rank. The CSV keeps the selected column order. Page CSV describes chart links in text. Full exports omit chart-only columns.

All nine analyzers share this behavior. Most reports apply predicates before selecting and sorting the requested page with deterministic tie breakers. Flip Finder’s quick picks and Trends apply projected filters within their service limits. All trades applies the filters across the full set. The CSV route accepts only registered tools, supported filters, and a single world. The server keeps the ranked rows in memory, emits groups of 128 records and allows two simultaneous exports per replica. The HTTP response is private and uncached. Errors return a status and a message without a file. Public API and assistant query limits remain in force.

**Quick picks** in Flip Finder calls the best-deals service. Minimum profit, recent sales, velocity, last sale and maximum ROI narrow the candidate set before the 200-candidate check. The quality check can reduce the final count. Warming or degraded snapshots hide unverified deals.

**All trades** uses the same calculation as the interactive grid. It joins the home world’s sale sample to the cheapest buying offers of the same quality, ignores implausible listings and excludes purchases on the selling world. Connected regions can widen the buying area. Source filters restrict where the cheapest offer was found. Profit per day uses the seven-day sales rate, with the recent sample as a fallback. Sale estimates can use the recent median capped by a credible local listing or a selected statistic. Missing observations are distinct from a zero price. Trade verification always opens current listings.

Use **Market data** for additional listing, sales and history fields. Changing a valuation assumption does not overwrite the observed listing. A hidden metric can still determine membership or order. Enter, Space or a tap opens the calculation. **Pin** or P on a focused row keeps a reference for comparison with the other results on the page. Arrows change the selected row. The comparison uses the displayed values, with percentage changes expressed in percentage points. Escape closes the inspector and clears the pin.

**Unrealistic prices** are left out of every analyzer until the reader asks for them, because one joke listing at 999,999,999 gil otherwise leads the ranking. The results say how many are hidden, with a **Show** link. **Filters** has the same choice as **Show flagged prices**. A Classic link that includes them keeps doing so.

**Recipe Analyzer** marks an unusually high listing. When a sale statistic has no observation, the row keeps its craft cost and displays **No sales in window**. Sell price, tax, profit and return are unknown. Native rankings put these rows last even when sorting by cost. A minimum profit or return of zero requires a priced result. By default, the beta counts recipes with missing material prices separately. Use **Include partial estimates** to match the classic calculation. It skips unpriced materials, which can exaggerate profits. Add **Unpriced inputs** to see or filter the number missing. Rows and exports retain a warning. The recipe return limit of 100,000% applies before ranking and filtering in both clients. Gil profit stays unchanged. Fractional sales rates and price changes retain their original precision during filtering. The links to include and hide partial estimates restart on page one and keep the remaining filters.

**Trip savings** distinguishes a gil amount, **Needed** when the home market cannot supply the order, and missing data. The **Travel needed** filter uses the same status as a saved Classic view. Price ranges apply to gil amounts alone. **Less than** supports strict numeric thresholds, including fractional rates.

Select a field marked **Applied** to revise it in place. Existing rules provide the same formatted amounts and durations as the Classic editor. A legacy combination the editor cannot represent exactly stays in the original link until replaced or removed. The optional filter editor and width controls load independently.

For a timestamp like **Last sold**, use **Time ago** for a moving window such as 7d to 1d ago. The 24h, 3d, 7d and 30d shortcuts fill this range. **Date range** takes local calendar values and stores fixed UTC bounds in the link. Changing one end preserves the other even when a local hour occurs twice. The filter labels show UTC. Leave either bound blank for an open interval. Without scripts, enter the UTC values directly in the format `YYYY-MM-DDTHH:MM`.

FC Crafting defaults to complete material prices and shows gross profit. Its listing request covers just the workshop outputs and their active inputs. An item crafting verdict requests the output and the ingredients of all possible recipes through two levels of subcrafts. Both reuse the larger snapshot if the selection exceeds 512 items or the older market service lacks the selection endpoint. Explicit partial estimates identify unpriced inputs and rank after complete projects. Materials and output can use different price signals. Leve calculations compare whole craft batches with buying a finished turn-in. Buy-only and craft-only modes narrow the results. The two renderers share reward probabilities. Vendor Sell subtracts purchase tax. Currency exchange uses the first marketable NQ reward. Gross gil excludes taxes, extra ingredients and bonus rewards. Market history columns do not change that estimate. An empty analytics window is distinct from an observed price of zero.

Venture and Scrip search links use the matching item’s position in the filtered ranking. A page choice takes priority over this initial jump. Ventures accept multiple retainer job families. Classic Venture, Leve, Scrip, Vendor Sell and FC Crafting links preserve their valuation area, including the regional default. A Vendor Sell view with the minimum cleared includes losses. Multi-world searches link to the listing’s actual world and quality in the table and the CSV. A tie on the selected metric always falls back to ascending item ID and quality. **Connected regions** widens purchase listings for Leves, Scrips, Vendor Sell and FC Crafting to enabled direct travel partners. Workshop output keeps the home region’s price. Equal prices keep the home region. Historical purchase signals stay regional. Leve reward pricing has its own scope in the beta. Recent sales samples and turnover still refer to the home world. Classic uses the same scope for purchases and rewards.

Quick writes go through the existing JSON endpoints and list sync service. The browser sends the expected account ID as a decimal string. The server compares it with the authenticated session before each write. Progress updates include the previous acquired count, rechecked in the document edit, and preserve quality, target price and quantity. These safeguards supplement normal access checks. No new browser session or list format is required.

See the [complete route inventory](topcoat-routes.md) for page-level coverage and the journey checklist. A server-rendered screen can still contain links to advanced controls in the full client.

### What still needs the original client

Keep the full runtime for advanced query combinations, specialized grid controls, collaborative list reconciliation and unsupported device documents. Test old preferences, offline queues, simultaneous sessions and revoked permissions on a disposable account before retiring a fallback. New browser tests should verify the renderer as well as the result.

### Local reactivity

Use Topcoat signals for control state. Define a signal in the Rust component, update it from an event, and bind text, visibility, ARIA state and form constraints in that same view. Use ordinary HTML for the initial page and working GET forms. A player should be able to start editing before any enhancement arrives. [Comparison filters](../../ultros/src/topcoat/fields.rs) read the actual form selection when the editor opens. [Table columns](../../ultros/src/topcoat/column_controls.rs) use the checked DOM order for native submissions.

For controls used only on demand, serve an inert Topcoat template from [the fixed public asset list](../../ultros/src/web/static_files.rs). The world picker, shopping-list picker, import dialog, stock editor and saved views load templates in parallel with the runtime when first opened. No cookies, market values, storage or request parameters go into the cached template. Fill in player data through text, property values or signal events after mounting. Only trusted Rust markup may contain expressions. Topcoat 0.12 compiles expressions at runtime. Keep the stricter script policies on plugin and release-control pages intact.

The [browser entry](../../ultros/browser/runtime.mjs) starts Topcoat once on public browsing pages. The document runtime hydrates the Rust signal declarations and owns their lifetimes. Tie page-specific listeners and subscriptions to the current content scope's abort signal. Topcoat can reuse DOM elements across visits. The [dialog adapter](../../ultros/browser/signals.mjs) gives subsequently inserted controls, such as cloned batch rows, isolated signal IDs. Dispose these scopes on close or replacement. The [regression test](../../integration/topcoat-signals.cjs) exercises early input, sorting, Back and repeated opens.

Use [Topcoat's scheduler](../../ultros/browser/state.mjs) directly for state that exists only in the browser. The [ranking inspector](../../ultros/static/workspace-analysis.js) needs the selected and pinned rows. [Recipe purchases](../../ultros/static/workspace-plan.js) and [stock deductions](../../ultros/static/workspace-basket.js) are private. The inspector uses a single selection for the entire table. Avoid a separate binding on every market cell.

[Shards and procedures](../../ultros/src/topcoat/controls.rs) register on Topcoat's router. Axum passes same-origin POSTs through with a fresh session. Small controls accept up to 4 KiB. Quotes and itinerary reviews have separate limits for item counts and listing IDs. Account reads check the viewer from the original document against that session, then use the database permission checks. Every response is private and excluded from caches.

[Update shards](../../ultros/src/topcoat/updates.rs) render sales, market books, retainer reports, shared lists, replacement itineraries and private price calculations. The page includes only the templates it can use. A websocket notification tells the browser when to refresh. Each refresh starts a new HTTP request so that revoked access takes effect even with an open socket. The [snapshot helper](../../ultros/browser/signals.mjs) lets Topcoat render offscreen while the previous view stays usable. Before displaying the result, check for newer requests, drafts or changes of account. Remove private content when access is denied.

[Search suggestions](../../ultros/static/workspace-search.js) warm a compact, content-hashed English search catalog (`/static/search-index/<hash>/en.json`, `immutable`) when the search input receives focus, leaving initial page loads untouched. Queries of two or more characters filter synchronously in memory with keyed DOM nodes so results stay visible and selection remains stable across keystrokes. An isolated shard (`/market-beta/suggestions`) serves as fallback while the catalog is cold-loading, on fetch failure, or for fuzzy typo queries with no local match. Partial queries stay out of navigation and preload bodies. The browser handles composition, debounce and keyboard focus. Market defaults use the Settings fields in a shard loaded when the dialog opens. The list drawer requests account links and active progress together. Only the numeric account selection crosses the wire. Device lists stay in the browser. The Discord sync procedure returns a boolean and leaves unsaved group edits in place.

[Shopping lists](../../ultros/src/topcoat/lists.rs) use native checkboxes and signals for action availability, confirmation and quantity constraints. Mount each authorized snapshot once and dispose its bindings on replacement. The [browser adapter](../../ultros/static/workspace-batch.js) checks that the submitted IDs and operation still match the review. Imports keep paste contents and quantities local through preview.

[Shopping controls](../../ultros/src/topcoat/shopping_controls.rs) use the same signal bindings for account and device trips. The device worker fetches public market stacks and calculates routes locally. Its order names, quantities and travel exclusions stay in the browser. The offline queue still checks the expected acquired count before writing and asks for confirmation after a conflict or an uncertain write.

The [alert preview](../../ultros/static/workspace-alerts.js) uses a shard with `live!` to show progress while fetching reliable sales medians. A market change cancels the previous request. Adjusting quality or discount reuses the same response. The inbox count and explicit transfer of a local alert use procedures. Browser permission prompts and push subscriptions stay with the device.

[Table controls](../../ultros/static/workspace-tables.js) load on ranking, Explorer and Exchange pages. An item page can use the same runtime for links without downloading the table controls. Bindings and browser effects share Topcoat's scheduler. Updates normally batch until the next microtask. Call `flush` before focus or native validation when it needs the updated DOM immediately.

Browser adapters handle storage, live market subscriptions, dates, focus and pointer input. Send browser values to Rust bindings with `send` and read them as `Event.data`. The app does not enable connected renders. Price and list subscriptions still use their existing services.

#### Updating Topcoat

The checked-in [runtime bundle](../../ultros/static/workspace-runtime.js) uses the TypeScript shipped inside the locked Cargo packages. The [build script](../../integration/build-topcoat-runtime.cjs) resolves the sibling packages and bundles the [entry point](../../ultros/browser/runtime.mjs) without patching upstream sources. Keep the Rust and browser versions together. From the repository root run

```sh
npm --prefix integration ci
npm --prefix integration run build:topcoat-runtime
npm --prefix integration run build:topcoat-runtime -- --check
node --test integration/topcoat-runtime.test.cjs
```

Run the browser suites above before publishing changes. The Node tests check the input digest, locked versions, scheduler, cleanup and the 19 KiB gzip budget for the complete runtime. Rebuilding with `--check` verifies the generated bytes.

### World and market controls

Use a labeled `select[data-place]` with the exact options the server accepts. The [picker](../../ultros/static/workspace-worlds.js) groups only those choices under their region and data center. The original field still participates in validation and submission. For a single world, use the shared `world_options` component so the fallback groups worlds even without JavaScript. Keep an empty option for optional choices such as “Any source”. Market scopes may use names, typed online list IDs or device list JSON values.

The [control](../../ultros/static/workspace-locations.js) can activate while history or rankings are still streaming. It loads the popup, its styles and the world directory on first use. Market defaults share the directory. Device lists supply their existing directory. A failed load restores the native control.

Item market and world changes submit immediately. Account settings wait for Save. Browsing a different region never changes home world cookies. Closing Market defaults discards unsaved picks. Saving changed defaults renders the page again in place.

### Progressive rendering

The homepage streams its heading, world control and shortcuts before waiting for activity. The pulse, movers and trades requests run concurrently with separate 1.1 second timeouts. On a single world it opens on trades worth making, or on movers when there are none. Trades use the lower of the feed’s sale estimate and the 30-day average, and rank by profit times daily sales, counting at most one sale a day. The rate is the seven-day one Flip Finder shows, since the feed’s own covers only the last six sales. Everyone selling on a world shares one ranking for 45 seconds. Analyzer, item explorer and currency controls precede their ranked results. The market tables use the requested statistics windows. Only the current page loads sales and floor traces. The first document contains all the server sections. On streamed routes the module starts as soon as the controls are available, and initializes any later elements after parsing.

Item pages read the existing listing and sales query directly. A normal chart uses the recent sales already in the response. A request for 7, 30, 90 or 365 days sends prices and listings first, then streams history. Declarative Shadow DOM slots put the chart above the listings without moving nodes in JavaScript. Browsers without slot support show the chart after the table. The historical read keeps its end open, rounds the starting timestamp down to the minute for cache reuse and labels the returned bucket size. A shaded range shows the 25th through 75th percentiles when the market service supplies them. Recent sales are drawn as dots at the time they happened with a running median, and far outliers sit on the top edge with a count. With scripts, [the plot](../../ultros/static/workspace-plot.js) redraws the same observations with axes, zoom and quality toggles. Period tabs fetch the public price series and replace the plot in place. A comparison still navigates. Empty and unavailable windows have distinct messages.

**The price summary** comes with the first response. [`answer.rs`](../../ultros/src/topcoat/market/answer.rs) takes the middle half of completed sales of one quality from the last 14, 30 or 90 days, whichever is the first to hold enough. An asking price never counts as evidence. Fewer than eight sales in 90 days reads as "Not enough sales". A run of recent sales away from that range lowers the confidence and is named, but does not move the price.

**The price chart** is [redrawn in the browser](../../ultros/static/workspace-plot.js) from two compact records in the page: `data-history` holds sales, or buckets when there are more than 2,000, and `data-market` holds today's listings, patches, vendor price and recipes. The rules sit in [`workspace-market.js`](../../ultros/static/workspace-market.js), which has no DOM code and is covered by `node --test integration/topcoat-market.test.cjs`:

- A bucket is the narrowest in which 70% of slots hold eight sales, then five, then three, with at least five buckets on screen.
- A line needs eight sales over three usable buckets. It breaks after more than one empty bucket and where a price is off the scale. Below that, the chart shows dots only.
- The middle 50% needs three neighbouring buckets of four or more sales.
- The likely wait adds the time to clear cheaper stock to the average gap between sales at or above the price, over 30 days. Below ten sales there is no estimate.

**Compare worlds** and **Buy, craft or vendor** load [their own module](../../ultros/static/workspace-compare.js) and prices when opened. The server's SVG and the Market depth list remain for readers without scripts. `npm --prefix integration run test:topcoat-price` drives all of this in a browser.

The shared shell caches a versioned icon sprite. Grid and field controls have separate styles. Chart interaction, viewing history, list editing and ads load separately when needed. On narrow screens the compact price trace reuses the server chart geometry. Opening it, following a history link or widening the window enables the detailed chart. The first ordinary phone visit skips the chart interaction module. History uses versioned public name blocks with credentials and referrer omitted. The ordered record remains in local storage. List and owner-specific responses stay private and non-cacheable. Full editors retain normal Leptos hydration and WASM.

Run `BASE_URL=http://127.0.0.1:31882 node integration/topcoat-timing.cjs` against the test instance. It warms each path once, then reports seven-request medians for first body, heading, completion, raw and estimated gzip bytes. The item probes also record the arrival of prices, listings and chart content. These are direct HTML timings. Time to interactive also depends on styles, images, ads, script scheduling, network and browser performance.

Add `--stream` to the timing command to compare the arrival of decoded controls or listings and the next server section under identity, gzip, Brotli and, when the local Node runtime supports it, Zstandard. A cached result can legitimately arrive in the same read. Check the delayed-render regression separately. Repeat through the proxy before enabling the pilot.

In release builds, the embedded workspace scripts and styles and the navigation sprite reuse compressed bytes on the server. The cache keys are the file names embedded at build time. A cold request selects the coding and generates the bytes once. The response still varies by `Accept-Encoding`. Development scripts and styles are read from disk on each request. These rules cover only public assets.

Use `BASE_URL=http://127.0.0.1:31882 node integration/topcoat-timing.cjs --compare` to compare initial HTML response times in cookie mode. This local check alternates batches of four simultaneous requests per renderer. It measures first body and completion without loading any assets. Some original pages defer work to later browser requests. Use a representative traffic mix and real data sizes to estimate production capacity.

For a browser comparison, run the same optimized server in cookie mode and use a local database. Omit `test-auth`. Set `PUPPETEER_EXECUTABLE_PATH` to the installed Chrome executable if the bundled browser is unavailable.

```sh
BASE_URL=http://127.0.0.1:31882 RUNS=7 node integration/topcoat-browser-timing.cjs /item/Gilgamesh/5057 /scrip-sources/Gilgamesh /items
BASE_URL=http://127.0.0.1:31882 RUNS=5 TOPCOAT_NETWORK=10mbps node integration/topcoat-browser-timing.cjs
BASE_URL=http://127.0.0.1:31882 RUNS=5 TOPCOAT_NETWORK=10mbps node integration/topcoat-browser-timing.cjs --recipe
BASE_URL=http://127.0.0.1:31882 RUNS=5 TOPCOAT_VIEWPORT=phone TOPCOAT_NETWORK=10mbps node integration/topcoat-browser-timing.cjs --journey
```

Set `TOPCOAT_ONLY=1` to measure a single Topcoat build. To compare two builds on the same market, point `TOPCOAT_BASELINE_URL` at the other loopback server. The probe warms both servers, alternates their order and checks that they show the same prices. `lcpMs` tracks the largest contentful paint and `itemControlsMs` records when live-price controls become available. On analyzers, `rankingMs` records when the full ranking accepts sorting and filtering. `transferBytes` includes background work. `pageReads` and `pageReadBytes` show how much came from runtime page requests. For `--journey`, compare the time to a visible price and `backToResultMs` alongside the counts of requests started before the click, on the click and on Back.

On a first compressed document visit, the server includes the page's CSS in the head. The title font uses a prefetch hint and `font-display: swap` so the browser can paint with the size-adjusted fallback while the font and scripts arrive. Prices can request the gil icon early. Leave the SVG sheet to `<use>` because Chromium fetches it twice with an image preload. After load, the browser caches the versioned stylesheets in the background and switches them on together when idle. If a player navigates sooner, the new page keeps the shared inline rules until the downloads finish and replaces the page-specific rules immediately. The `TC_CSS` cookie stores only the build version. A matching version uses regular stylesheet links on future visits, including when the browser has evicted a file. Uncompressed requests, requests with `Save-Data: on`, plugin consent and runtime snapshots always use the links. Without JavaScript the inline rules stay in place.

Each run starts in a fresh browser context. The probe reports medians for a first visit, a return after opening a blank page and then a same-tab reload. A return and a reload can share HTTP cache entries while incurring different text layout costs. Each context is signed out with the same world, locale and dark theme. It disables ad slots and intercepts external requests. Transfer size includes same-origin entries in browser navigation and resource timing. HTML size counts the encoded body alone. The [resource tracker](../../integration/topcoat-page-idle.cjs) waits for completed bodies, a 550 ms quiet interval and a browser frame with fonts ready. It excludes a matching background revalidation after a cached API response. Network use outside the document, including browser cache maintenance, can cost more.

First paint can be just the shell. On a populated item route Chrome Element Timing records the lowest NQ summary as `summaryMs` and the first listing’s unit price as `firstOfferMs`. A phone may show only the summary. An amount must paint in the initial viewport in every run for its timing to appear. The probe times the digits separately from the gil icon and checks that NQ summaries agree, including whether a price was present. A populated Iron Ingot summary must have a visible text timing. `enhancedMs` records the original hydration event or the first enabled beta toolbar. These milestones differ in scope. A visible toolbar can precede a long-running chart or table. It fails on unexpected renderer selection or startup archives in the beta. These numbers describe local browsers and fixtures. Recheck on the production network and with ads before changing defaults.

Use `TOPCOAT_VIEWPORT=phone` for a 390 × 844 touch viewport on the same desktop CPU. Add `TOPCOAT_CPU_SLOWDOWN=4` to run the renderer under Chromium's fourfold CPU throttling. `TOPCOAT_NETWORK=10mbps` limits downloads to 10 Mbps and uploads to 2 Mbps with 75 ms added latency. For a slower connection, `TOPCOAT_NETWORK=1.6mbps` uses a 1.6 Mbps download, the same upload and 150 ms added latency. Keep the build and host idle while collecting timings.

For `--journey`, set `TOPCOAT_CLICK_DELAY_MS=0` to click as soon as content paints and the toolbar works, or `200` to wait another 200 ms. The default waits for the whole page to settle. `clickAtMs` records the actual start of the click relative to opening results.

Set `TOPCOAT_RETURN_VIA=site` to test a return through the same origin’s `/robots.txt` instead of `about:blank`. For example, use `BASE_URL=http://127.0.0.1:31882 RUNS=5 TOPCOAT_RETURN_VIA=site TOPCOAT_NETWORK=10mbps node integration/topcoat-browser-timing.cjs /item/Gilgamesh/5057` or replace the path with `--recipe`. The probe checks the intermediate text response and lets its requests settle before navigating back to the test URL. The return record includes `via` with the value `site` or `blank`. Both tests navigate directly. Use `--journey` to time a click from a search result.

`--recipe` checks a Blacksmith ranking with the same market, profit filter and listing-based costs in both clients. It requires a seeded market with a profitable recipe. `firstProfitMs` records the first visible profit text for the top-ranked item. On a phone, classic can paint a table and then switch to cards. The probe observes both, uses the earlier visible paint and records the later card time separately as `mobileCardMs`. It rejects a run if the measured quote differs from the final quote or the two clients disagree on the item or amount.

`--journey` starts from the filtered Metal category on Gilgamesh, follows Iron Ingot and goes Back. Seed active listings for item 5057 first, including at least one NQ listing. The probe requires matching first prices in both clients and verifies the restored market and query. `clickToSummaryMs` and `clickToOfferMs` measure from activating the result to painting its lowest NQ summary and first listing respectively, across a client transition or document load. The NQ summary must paint in view on every run. The first listing time is omitted if it was below the viewport during any run. See the [measured comparison](topcoat-validation.md).

### Navigation and preloading

Mark public read-only destinations with `Browse` in the [route table](../../ultros/src/topcoat/routes.rs). Mark a page that shows an account's own data or takes edits with `Private`. Both kinds open in place and accept runtime requests in Axum. Only `Browse` routes load before a click and give sidebar sections their intent prefetch. Use Topcoat's `link` component or `link_attrs` with `PrefetchMode::Intent` for eligible anchors. A hover, focus or touch can start the request. Topcoat handles request reuse, navigation, history, scrolling and focus.

Topcoat issues a same-origin POST with `X-Topcoat-Runtime: true`. Its `RuntimeLayer` decodes the signals and reruns the GET route. Direct requests stream the shared shell. Runtime requests render the complete shell and pass it to Topcoat as one view, which Topcoat encodes as a snapshot. Snapshots of `Browse` pages can be reused for ten seconds, in this tab's memory only. `Private` pages use `private, no-store`. A change in the viewer, build, language or renderer can require a fresh document.

An idle tab on a public page can prepare up to three destinations in sequence. It starts after load, except that a filtered Explorer can start as soon as its controls are ready. An exact item name takes priority over partial matches. The candidates are home shortcuts, guides, the first items in search, Explorer, exchange or analyzer results, and neighboring market tabs. When navigating between public pages, the previous address, including its filters, gets a fresh read for Back within the same three-page limit. Passing through a private page clears it. These reads use the same cache and signal checks as hover. One request slot stays available for the player's next selection. Data Saver, 2G connections, hidden tabs and offline browsers skip idle reads. Hiding the tab or changing a preference cookie invalidates prepared pages. The [browser probe](../../integration/topcoat-prefetch.cjs) checks cold and repeat CSS delivery, reuse during a request, Back, invalidation and the public shortcut list.

While a page request runs, the browser can fetch scripts for controls and likely stylesheets. The stylesheets stay inactive until the visit. The returned head determines which sheets to apply and which modules to preload. A prepared module executes only when the page imports it. Search still waits for focus or input, then fetches its code and index together. Keyboard selection can prepare a public result while focus remains in the input.

Use `data-topcoat-link="never"` for links that should navigate in place only when clicked, such as a saved view or a full price chart. Mark a public GET form with `data-tc-browse="true"` only if its action and every submit button's `formaction` lead to a `Browse` route. Search, market selection, filters and pagination submit through Topcoat after native validation. The address keeps the submitted fields in order and any fragment on the action. Back and Forward restore the applied filters. If a request takes longer than 150 ms a thin bar appears above the current page.

Topcoat hands a page it could not fetch to the browser. `recover` in [the entry point](../../ultros/browser/runtime.mjs) steps in only when the connection itself fails. It asks the site for one small file. If that answers, the browser loads the page as before. If not, the current page stays, a message offers **Retry**, and the visit repeats by itself when the browser reports a connection.

The shell lists both kinds of route on `#tc-runtime`. The entry point opens a plain link in place if its address matches one, so a link needs no attribute unless it should load on hover. A mouse press on a link without that attribute starts the request, and the click that follows uses it. A `Private` page is replaced whole instead of morphed: its signals, form edits and listeners never reach the next page, and none enter it. Its scripts therefore have to stop when the page's `signal` aborts, as they would when a document unloads. Scripts show the result of a save with `visit` from the entry point, which falls back to an ordinary load. A page's own stylesheets finish loading before it is shown.

Sign-in, invitation, device-list and consent pages, unmarked forms, downloads, form posts, and Classic links use browser navigation. All links and GET forms still work with scripts disabled. A `Private` page is never requested before a press. Preloads do not enroll visitors or count as fresh document visits. Live price and shopping-list updates remain scoped to their own feeds.

The browser suite includes the [world picker](../../integration/topcoat-worlds.cjs) and [navigation](../../integration/topcoat-navigation.cjs) probes. [A third probe](../../integration/topcoat-in-place.cjs) walks through the account pages as the demo player and compares each with a full load (`npm --prefix integration run test:topcoat-in-place`). The first two exercise touch and keyboard selection, a reduced visual viewport, restricted source markets, Back, failed requests, and unchanged document identity. Run `node --test integration/topcoat-worlds.test.cjs` to check the hierarchy and submitted values without a server.

### Interaction checks

For a repeatable contrast and theme persistence check, run `npm --prefix integration ci` once, then `BASE_URL=http://127.0.0.1:31882 npm --prefix integration run test:topcoat-themes`. This local check uses the actual appearance controls on the item, Scrips, Explorer and list pages in phone and desktop layouts. It checks every palette in dark and light mode, including the original cookies and local storage keys. It uses reduced motion and disables ad slots. With `TEST_PRICING=1` and a populated Gilgamesh and Faerie market, the same script adds the detailed comparison, stock-aware basket and column width editor. The accessibility library stays in the test harness. Review focus, keyboard behavior and chart legibility separately.

On `/item/Gilgamesh/5057`, check both unit prices, the best price in the data center and region, the cost to craft, the daily sales and the unit count. Choose HQ and check that the NQ price remains available for comparison, while the other tiles reflect the filter. If the region’s best offer is also the data center’s, one tile covers both. The answer above the tiles sends you to another world when the saving is worth the trip, and names the data center if it takes a longer one. The median under **Sales/day** opens the **Real price** disclosure, which shows the two estimates and sample counts, using the same recent sales and upper-middle median as Classic. The vendor price opens the shop locations. In a narrow window, use **More** for the remaining sections. [The item interaction test](../../integration/topcoat-item.cjs) repeats these journeys with and without scripting.

**Compare worlds** widens the market to the region. Tabs and counts refer to the market above the book. Choose **Back to** the starting market to restore the original world or data center and Flip Finder check. Choose a world in a row to start a new lookup there. In either case, the quality, sort order and listing exclusions follow the item.

Under **Compare worlds**, enter a minimum number of units to rank by the total price of the cheapest single qualifying stack on each world. The result includes the full quantity, including any surplus. Ties prefer fewer units. Unavailable worlds remain visible at the bottom. Prices are before taxes. For a combination of stacks, select **Bulk basket**, enter up to 9,999 units and compare a single world with the split order. It uses the same bounded solver as the live item page. It labels incomplete or approximate results and excludes taxes and travel.

**Use from stock** on the basket applies up to the requested amount from the item’s saved on-hand count. Only the selected item and quantity go to a private calculation. The URL, clipboard links and saved inventory stay unchanged. Covering the full amount requires no market request. Stock is a single count per item. The quality filter controls which remaining offers the solver can buy.

**Charts** expands a study above the listing book. Check `/item/Gilgamesh/5057?mode=candles&range=7d` and `/item/Aether/5057?group=world&view=grid&range=1mo`. Price, range and candle views reuse the same adaptive price history. A bounded density chart reads just the sale-count grid. Only a single-world overlay requests undercut pressure. Switching the mode or selecting dates can return a private HTML fragment through `X-Ultros-Market: chart`. The original document, placements and offers remain mounted. Direct links, the dates form and paged readings work without the script. The quick comparison still overlays two markets and uses fixed intervals to avoid comparing different bucket sizes at the same timestamp.

Compare like markets at `/item/Gilgamesh/5057?view=overlay&against=Faerie&quality=nq&range=7d&goal=950#market-history`. Detailed comparisons request both peers on the same time grid. The difference uses the latest interval with trades in both places and the chart’s weighted average, median or closing price. The cursor and readings retain fractional averages. A candle comparison uses aligned panels. Density, listing floor and undercut activity refer to the primary market only. Use the quick chart for different market levels.

Set a **Price goal** in gil per unit, or follow the marker beside a lowest NQ or HQ quote. The count covers visible market intervals with trades. Each average, median or close receives one vote, regardless of the number of individual sales. Percentage and density charts keep the setting but hide the line. The alert link opens a prefilled form without saving anything. HQ has a matching alert type. The NQ link explicitly offers an any-quality alert.

**Sell & craft** evaluates the selected quality or the quality with the most relevant sales. A single-world page uses that world for selling. A broader scope needs a home world in the selection. The price and volume calculations reuse the current listings, sale sample and shared sell calculator. Only a craftable item requests a material-price snapshot, which the **Craft for** tile above also reads. The comparison uses the saved price zone when valid, falls back to the data center around the selected world, honors the crystal preference and checks two levels of intermediate recipes. A partial estimate shows a lower bound. If none of the ingredients have a price, the estimate reads **Unpriced**. Apply on-hand materials explicitly to reprice the estimate without decrementing stock. **View recipe** carries the quality, crystal and stock choices. Only the stock flag travels in the URL.

The Scrips table distinguishes jobs that produce the same item. Identical payouts from repeated shop groups count once. The currency selector uses the original grid’s scrip keys. You can rank by price per scrip, total cost or payout, restrict prices to listings and include crystal costs. The default uses the cheaper of a market listing and an NPC price, omits crystals and skips crafts with missing prices. Gathering-only searches need no listing snapshot. Historical material prices are optional. Missing sales can use listings, which the table labels. The original grid uses a single recipe per item and skips gathered turn-ins. A count difference can reflect those rules.

The nine analyzers and Item Explorer share one row of controls, `form.tc-bar`. It holds the item search, the world, one or two choices specific to the tool, and the **Filters** and **Pricing** panels. [The bar](../../ultros/static/workspace-bar.js) applies a choice in the row at once. A panel applies when it closes, by its button, a press outside or the other panel. Escape closes it and puts its fields back. Everything is one form, so without scripts the same controls submit together with **Apply**. The number on **Filters** counts what is applied, and each applied filter below the row has its own link to remove it. **Filter another column** opens the typed editor. Put a new control in the row only if most visits change it.

**Trends** plots hourly volume-weighted average prices for the last 24 hours from the existing snapshot. Move or hide **24h price** independently of **vs VWAP**. The chart supplies a text summary for the page CSV. Missing hours are gaps. The percentage compares the current listing price with the volume-weighted average for the selected period. An empty period stays empty even if another period has sales.

The list directory separates leaving a shared list from deleting an owned one. The confirmation shows the affected list and checks the current access path again. Leaving a direct share can preserve access through a group. Test multi-selection and MakePlace imports on device and account lists, including unknown names and quantities. Review the matching items before applying changes.

In **Shop**, the item count beside the list title takes you straight to the rows, including when scripts are off. This shortcut respects the current filter and page. Use **Alerts**, **Share**, **Offline** or **Editor** for other list tasks. The last two columns show the starting unit price and the cost of the available units. **Unpriced** counts units for which the current market has no supply.

**Travel** uses the list’s current market as its outer boundary. A home-world or home-data-center limit can narrow that area. World and data center exclusions apply on top. These settings belong to the link. They carry through shopping, recipes, crafting, the purchase comparison, edits and the full editor. Home follows the viewer’s existing preference. A missing home or unresolved data center gives an explanation with a reset. Linked item pages receive the equivalent excluded worlds within the list’s market. An offline device copy keeps the shared market.

The account list uses the same available-unit calculator as the live editor. It allocates quality-specific rows first and avoids counting a physical listing twice. Partial coverage is visible. A target in an account or device list opens **History** with that price, quality and market selected. Only those comparison settings and the item appear in the URL. The account list shows the gap to the lowest unit price in **From**. Whole-stack costs can differ. **Plan stacks** carries one row’s remaining quantity, market and quality to the item planner. It does not reserve inventory or coordinate purchases across multiple list rows.

**Compare trips** opens `?mode=routes` to check the cost of whole stacks. The server streams the controls before solving. [Both renderers](../../ultros-frontend/ultros-calc/src/list_routes.rs) consider orders for the same item together at each set of stops. If a stack fits more than one order, the planner can swap it for another stack to avoid a shortage or reduce the cost. Orders that require HQ or NQ have priority, then the planner covers as many flexible units as possible and compares outlay. A stack goes to a single row, including its surplus. The best trip found opens first. Each world shows the physical stack sizes, quantities, quality, unit prices and subtotal. Review a count from the applicable row. Market notifications flag the quote for refresh. A list edit, permission change or reconnect can reload the comparison.

**Lock trip** keeps the selected stacks, order and costs in the current tab. Record all or part of the quantity needed at a stop. Undo the latest purchase or mark a missing stack **Unavailable**. **Open companion** offers the same counts in a small window. **Review new prices** compares the remaining order without spending the same listing again. Switching routes checks the selected quote again. No listing is reserved. Closing or reloading the tab ends the itinerary, but saved list counts survive.

On a locked account trip the server checks grants, row identity and counts before each purchase. Live list updates only refresh counts and permissions. Pausing the feed still allows a one-time confirmation. Offline receipts keep the original expected count and an absolute new count. If another shopper changes the row, compare the two counts before deciding which to keep. Changes to a recipe or order can require the full editor.

A device list runs the [shared calculation](../../ultros-frontend/ultros-device-trips/src/lib.rs) in an optional worker. Only **Compare trips** loads the solver. The price request contains the selected market and public item IDs. The list document, required quantities and receipts stay local. New quotes require a connection. A locked trip accepts purchases offline in its open tab. Both editors limit a quote to 256 outstanding rows.

The comparison uses market-board prices before tax and travel fees. It excludes NPC vendors, so its unit reference can differ from a project with NPC purchases enabled. The search always includes the home market and the full selection, with a limited set of intermediate trips. A very large combination of quantities and offers may exceed the shared allocation budget. In that case the planner reserves whole stacks for quality-specific rows first and marks the result approximate. Some cheaper combinations can be missed. When a list exceeds 256 outstanding rows or 25,000 listing references across those rows, the comparison offers a link to the full editor. It never compares just the first part of a book.

Use **Filter this list** on long shopping lists to match part of the name or item ID. The filter and **Still needed** apply before pagination. Totals, assignments and device copies always cover the entire list. A pending count has a **Review row** link when its row is outside the current page. This opens one row on the same authorized list, even if it is now complete. If the row has disappeared the saved count stays on this device for review. The shopper can discard it once they have checked the list.

**Save offline** on an open account shopping list stores the original count, requested count, row identity, need, quality and retry state in a viewer-scoped browser record. It omits item names, list titles and session data. The directory links back to pending rows. Reopening the list, returning to the tab or reconnecting checks the account, access and current row before retrying. A matching saved count clears the draft without a second write. A changed need, permission or count prevents automatic replay. When only the acquired count changed, keep the confirmed count or explicitly set the saved one. A second change during review requires another decision. Resolving the last change with the keyboard returns focus to that item when it is still visible. An interrupted online save can be kept for an explicit check. Counts are absolute. Confirmed totals stay separate from pending changes. Editing the same list in the full editor can pause these writes. Purchases for recipe materials carry a project flag. The server verifies the combined need and the project version in the same operation so an ingredient purchase cannot create a manual order. A change in the recipe’s demand requires a fresh count. The queue does not cache a private page or store structural changes, crafting completions or sharing changes.

Choose **Offline** on a list you own for a separate device copy. Choose **Save device copy** while connected and wait for **Available offline** before closing the tab. All confirmed shopping rows are included across filters and pages, with the pricing area, quality, counts and targets. Recipe ingredients become ordinary shopping rows. Only the new list is edited locally. It has no membership, alert rules, account identifiers or link back to the source document. Anyone with access to this browser profile can read it. The separate editor loads only after confirmation.

Account lists subscribe to authorized list changes and up to 2,048 distinct market items. Price notifications use the same travel limits as the quote. A single subscription combines complete data centers and the eligible worlds in partially excluded centers. The list document and the listing book remain on the server. A version check closes the race between the server read and the subscription acknowledgement. Direct shares and changes to group or role membership wake the affected list subscriptions. A downgrade closes edit controls. A viewer change or loss of access stops the live view and clears the list. Overlapping grants retain the highest remaining permission. Check a second browser changing a quantity while the first has an edit open. The draft must stay intact until the user finishes or cancels it. Pause and resume also exercises the missed-update path. Device lists continue to use their separate local document.

Use `/` or `Ctrl/Cmd + K` to focus search. On the price chart, use the arrow keys for individual observations, Home and End for the range, and Page Up and Page Down for ten observations. On the detailed chart, **Previous reading** and **Next reading** advance a single observation, including when several listing changes are close together. The counter follows the observation number and the vertical cursor follows time. The **Chart values** disclosure exposes readings without pointer input.

The browser suite uses a disposable local login, creates and deletes a list, and checks stale progress and account-change rejection. The [ad checks](../../integration/topcoat-ads.cjs) use a stub loader and simulated slot status. They cover a filled placement, keyboard access to the opt-out link, the inline banner and the desktop rail across six widths, including a sidebar change at 1352 pixels. The main suite checks unfilled slots and anchor dismissal. Verify real ad inventory separately. Run with populated market data for price and chart checks. The suite also works with a fresh development database, where data-dependent interactions are skipped.

## Beta deployment and rollback

### Comparing the two renderers during the pilot

When the rollout is enabled, successful document GETs emit separate Prometheus metrics on the existing metrics listener. The `mode` label is `server` for pages without hydration, `full` for people in the beta using Leptos (including automatic fallbacks), and `classic` for people using the original site. The `screen` label groups home, item, explorer, analyzer, lists, retainers and other pages. There are no URL, search, world, list or account labels. Disabling the rollout removes these observations and the extra body wrapper.

Compare the time to the first nonempty HTML chunk with the time to finish delivering the body to the next middleware. The latter includes backpressure. These timings exclude browser work, and final buffering or compression can change what actually reaches a visitor. The byte counter is uncompressed HTML for completed responses. Use the browser probe for total transfer, including images and scripts.

```promql
histogram_quantile(0.95, sum by (le, mode, screen) (
  rate(ultros_document_first_chunk_seconds_bucket[15m])
))
histogram_quantile(0.95, sum by (le, mode, screen) (
  rate(ultros_document_complete_seconds_bucket[15m])
))
sum by (mode, screen, outcome) (rate(ultros_document_responses_total[15m]))
sum by (mode, screen) (rate(ultros_document_html_bytes_total[15m]))
  / sum by (mode, screen) (rate(ultros_document_responses_total{outcome="complete"}[15m]))
```

Look at complete, dropped and error counts separately. A dropped body can still finish in the background to clean up the reactive owner. Check the ordinary HTTP status counters and service errors too. These body metrics alone cannot measure requests that failed before streaming or tell a deliberate **Classic view** visit from an unsupported workflow. Small cohorts and unlike pages can skew comparisons.

### Split deployment

The [Compose example](../../docker-compose.split.yml) uses two web services behind one origin, with shared session keys, OAuth settings and database. Both skip migrations and retain old package assets. The market service owns ingest, market processing, bot and migrations. The beta runs on these services without another process or database pool.

Map the service names and ports to the current installation. Verify proxy buffering, cache behavior and traffic draining at the edge. Record each deployed revision and image digest immediately before rollout.

### Release sequence

1. Smoke-test against disposable data. Build a release without `test-auth`. Verify that the same image runs the market and web roles. For installations with automatic updates, coordinate the rollout and retain the last working image digest for rollback.
2. Put the same release on both web replicas with the gate off first. Set `ULTROS_TOPCOAT` on the web services only, keeping the shared environment, worker, keys, origin and database intact. Drain one web replica at the proxy, recreate it with `docker compose up -d --no-deps --force-recreate <web-service>`, check `/healthz`, HTML and current and archived packages, then restore traffic. Repeat on the second replica.
3. **Check the market release separately.** The new web tier requests selected prices for up to 512 items. While an older worker returns 404 for that endpoint it reads the existing columnar snapshot. That costs more data between services. The weekly trend batches and Flip Finder quality reads also require a current market service. Check those reports, pricing latency and totals before enabling the switch. The five Market Heat categories also depend on the [rollup scheduler](../../ultros-clickhouse/src/rollups.rs) refreshing the category map when the ingest worker starts. Coordinate a normal worker upgrade to the matching image with the web gate still off. Keep only one active ingest and bot owner. Verify the worker’s health, lease, incoming events and successful category refresh before proceeding. If the worker is already current and the map is fresh, no restart is necessary. A read of the active ClickHouse database should return five nonempty groups.

```sql
SELECT category_id, count()
FROM item_category_map FINAL
GROUP BY category_id
ORDER BY category_id
```

4. Repeat the one-at-a-time web recreation with `ULTROS_TOPCOAT=cookie` and the same pinned image. Environment changes need container recreation. Only invite testers once both agree. The Labs setting is discoverable when enabled, and anyone can set their own preference in any supported language.
5. Check both origins directly. Each must return 200 and `Cache-Control: private, no-store`. Expect `x-ultros-renderer: leptos`, then `server`, then `leptos` for the three item requests. Confirm the same results through the public HTTPS origin with clean and opted-in profiles.

```sh
for port in 8080 8082; do
  base="http://127.0.0.1:$port"
  curl -fsS -o /dev/null "$base/healthz" || exit 1
  for cookie in "" TOPCOAT=1 TOPCOAT=0; do
    curl -fsS -D - -o /dev/null -H 'Accept-Language: en-US' -b "$cookie" "$base/item/Gilgamesh/5057" |
      grep -Ei '^(HTTP/|cache-control:|x-ultros-renderer:)'
  done
done
```

For an automated check, run the [read-only rollout probe](../../integration/topcoat-rollout.cjs) from a checkout with Node and access to both web ports. Local port forwards work. Run it with `off` before inviting testers and after rollback, and with `cookie` after the opt-in rollout. It reads health and requests the same item repeatedly, checking the renderer, theme, cache policy, opt-in state, duplicate and invalid cookies, a locale override and a one-visit return to classic, the Labs switch, gap list and sidebar exit. It requires no fixture prices, user session or market token. A bare HTTPS origin works if the proxy forwards `/healthz` and the renderer header.

```sh
node integration/topcoat-rollout.cjs cookie http://127.0.0.1:8080 http://127.0.0.1:8082
```

6. Preserve cookies and bypass shared HTML caching. Compare the arrival of the heading and final body at the origin and through the proxy with compression enabled. Confirm the actual edge forwards chunks before relying on progressive rendering. Keep normal caches for versioned static assets. Check signed-in and guest switching, device lists, permissions, both color modes, locale fallback, ad opt-out and slot dismissal. Compare errors, response time, market latency, pool saturation and transferred bytes by renderer. Resume automation only once the tracked image and intended settings agree.

To exit individually, use **Return to classic Ultros**. For global rollback set the gate to `off` on both web services and recreate each in turn as above. Smoke-test with `TOPCOAT=1` and confirm classic HTML and no switch. If a binary rollback is needed, pin the recorded previous digest and repeat, preserving the package archive. A renderer rollback only needs the two web services. It leaves the market worker and ClickHouse category map in place. Re-enabling cookie mode honors preferences left in place. No production change is made by this runbook.
