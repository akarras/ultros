# Topcoat beta validation · 2026-12-16

The [December 28 performance update](#topcoat-browsing-performance) compares two Topcoat builds and measures early clicks, phone loads and background traffic. The original evaluation below compares Topcoat with Classic.

**Keep the beta opt-in on ultros.app.** The same origin lets a player try the beta, return to classic and keep the same account, cookies and browser data. Enable `ULTROS_TOPCOAT=cookie` on both web replicas after deploying the same image with the gate off. The [rollout guide](topcoat-beta.md) covers the split deployment, testing, monitoring and rollback. No production service was changed during this evaluation.

On a simulated 10 Mbps connection, a cold desktop Iron Ingot visit transferred **108.6 KB in Topcoat and 5.34 MB in classic**, a 98% reduction. The 866-gil NQ price appeared at **340 ms in Topcoat and 404 ms in classic**. A return through a blank page favored classic at 148 ms versus 208 ms. From a settled category search the two were within 4 ms of each other. The [current measurements](#current-release-measurements) separate these cases.

The [market controls follow-up](../qa/topcoat-market-controls/README.md) covers the revised item page, hierarchical world picker, in-place updates and newer release measurements. Its local network timings use different conditions from the throttled measurements below.

## Parity at the December 16 evaluation

The [December 29 feature audit](topcoat-parity.md) supersedes this section for route counts, translated pages, presets and remaining gaps. The figures and behaviors below belong to the earlier build.

The [route inventory](topcoat-routes.md) covers all 56 patterns in the site router. Topcoat handles 49 English defaults, five informational pages use shared server markup without hydration and two older analyzer URLs redirect. This is route coverage. **Full feature parity remains open.** A route can contain multiple documents, saved layouts, market modes, permission levels and client-side states.

| Workflow | What the beta covers | Remaining boundary |
| --- | --- | --- |
| Price an item | Listings, live updates, exclusions, HQ and NQ, market depth, stack plans, sell and craft estimates, on-hand stock, maps, recipes and alerts. History includes aligned market comparisons, price goals, candles, density, floor and undercut activity. Stock can reduce the quantity to buy in the basket. | Validate the live feed and large real-world books. A single qualifying stack and an optimized basket answer different questions. |
| Compare opportunities | Nine analyzers, 28 shared starting views, pricing choices, editable filters, local date ranges, required travel, ranking, resizable columns, pinned row comparisons, saved layouts with optional market pins and page or full exports. Item Explorer and Currency Exchange share table controls. | Recipe estimates with incomplete costs require an explicit choice. Unsupported or conflicting legacy parameters use classic. The advanced-grid link can carry only options the original tool understands. Full exports re-run pricing and exclude page-only charts. |
| Prepare shopping and crafting | Reviewed imports, bulk actions, list selection, gear, build plans, inventory, estimates and projects. Account lists include travel limits, whole-stack trip comparisons, roles, groups and invitations, live access changes, offline shopping counts, leaving and deletion. Both account and device lists support locking a trip, reviewing prices and recording purchases per stack. | Trips with more than 256 outstanding rows, pending classic document edits, merge conflicts and unsupported device documents still need the original editor. For counts that sync, keep Shop open before going offline. An owner can save an independent device copy to reopen offline. It uses a separate WASM module. A saved account copy may need the codec to check pending work. |
| Manage an account | Preferences, themes, onboarding, retainers, balances, groups, alert rules, inbox, isolated plug-in pairing and device management. | Local fixtures exercise permissions and state transitions. Verify real Discord, Lodestone, push, plug-in and ad delivery in a controlled rollout. |
| Use a translated client | A selected non-English locale keeps the translated Leptos application. Language and existing preferences survive switching. | Translated Topcoat layouts, localized item data, search and formatting remain a migration project. |

An example worth testing with a returning account is a Recipe Analyzer bookmark containing both an old `sort` and a new `rank` that disagree. A second example is a saved column selection with an unknown field. The [bookmark translator](../../ultros/src/topcoat/analysis/legacy.rs) declines ambiguous conversions. Preserve the original view and compare the fully resolved controls before accepting new aliases.

Keep **Full tools** available for one visit on ordinary pages. The plug-in routes limit query parameters. Use Settings to change renderer before visiting those routes. An invalid or duplicate rollout cookie selects classic.

## Project audit

### Strengths to preserve

- **Shared calculations.** Topcoat calls the existing market and analyzer services. Both clients can use the same typed filters, recipe and travel costs, list operations and starting views. Shared business logic makes it possible to compare actual rows and prices across renderers.
- **A useful first document.** The user can follow links, change server filters, page through priced results and read chart values with JavaScript disabled. Interactive features load around the document. Keeping native forms and shareable URLs makes Back, keyboard navigation and failure recovery practical.
- **Incremental migration.** The existing server owns identity, markets and access checks. The rollout switch changes presentation. Preferences written by the beta have their own keys. Explicitly saved classic views are preserved. A renderer header and bounded server metrics make it possible to measure and reverse the rollout by route.

### Risks and priorities

1. **Two clients can disagree about prices.** Compare the same snapshot, quality, tax rate, pricing signal, scope, crystal cost and treatment of unpriced materials. Match item IDs, rank and values across page boundaries. In Scrips, different jobs and gathered turn-ins can intentionally add rows. In Flip Finder, quick picks are bounded, while All trades uses the complete scan. Label those differences in the UI.
2. **The server does more work on some visits.** Measure first bytes and completion separately. Test the expensive scans and complete downloads alongside common item reads. Track queueing, pool demand and query latency before adding caches. Never cache personalized HTML publicly. Keep interactive requests isolated from the ingest worker.
3. **The most consequential failures involve existing data.** Keep the offline queue and conflict checks in front of writes. Verify old browser profiles, permissions changing while an editor is open, account switches and recovery after a lost response. Preserve access to classic during the pilot.
4. **Maintainability depends on shared contracts.** Keep business rules and preset definitions in shared Rust code. Test conversion both ways for each legacy query, including hiding, reordering and filtering. Split new controls by workflow so they load only when needed. Treat URL and CSV behavior as compatibility requirements.

### How the wider project affects the rollout

| Area | Strength | What to watch |
| --- | --- | --- |
| [Web and market services](../../ultros/src/roles.rs) | One binary supports a single process and a split installation. The HTTP market client and the in-process client expose a shared pricing interface. | The web tier can scale separately. Keep ingest and bot ownership on one worker. A new interface needs a mixed-version test and a documented upgrade order. |
| [Listings and history](../../ultros-clickhouse/src/rollups.rs) | Current offers, completed sales and analytical rollups can have different refresh schedules. The dashboard marks missing sales and stale listing counts independently. | An unavailable signal must not look like zero activity. Track the freshness of each source and the cost of background refreshes independently from page rendering. |
| [Device documents](../../ultros-list-doc/src/lib.rs) and [account access](../../ultros-db/src/lists/permissions.rs) | The beta reuses document operations and the server authorizes access. The editor runs only where needed. | Treat document versions, local caches, revocation and group membership as part of the migration. Test interoperability with the game plug-in before changing the default. |
| [Data and localization](../../ultros-frontend/ultros-i18n/README.md) | Existing locale catalogs, packed game data and shared item records give both clients stable identities. | Port one workflow at a time with the same locale for search, market labels, item names and numbers. English chrome over translated records would leave the task partially translated. |
| [Release checks](../../check_ci.sh) | Server, client and JavaScript tests cover different failure modes. The local harness can compare actual rendered prices and account transitions. | CI does not exercise the full browser suite. A small seeded renderer comparison would catch missing prices, stale assets and hydration differences before release. |

### Dependency audit

On 2026-12-16, `cargo-audit 0.23.0` and the [CI summary](../../scripts/summarize_audit.cjs) compared production at `a6df3cc24` (1,133 dependencies) with the beta lockfile (1,145). Both used the same [RustSec database snapshot](https://github.com/RustSec/advisory-db/tree/e6a4960f44887d97ef7978baf51dbfcb12c89ef2) with 1,651 advisories. The [CI audit](../../.github/workflows/rust.yml) reports these findings separately from the deterministic tests.

Both audits returned exit code 1. All nine findings matched by advisory ID, package and version. The 33 warnings also matched, including 10 unmaintained, 20 unsound and three yanked entries. The graph identifies dependencies for review. Reachability in the deployed application needs separate analysis.

| Locked dependency | RustSec IDs from 2026 | Follow-up |
| --- | --- | --- |
| `rustls 0.22.4` and `rustls-webpki 0.102.8` | 0346, 0349 for rustls and 0049, 0098, 0099, 0104, 0382 for webpki | Start with the Discord path through Serenity 0.12.5 and tokio-tungstenite 0.21.0. Test gateway reconnects after updating. |
| `rkyv 0.7.46` | 0235 | Review all archive readers. Verify compatibility with existing [game packs](../../xiv-gen/Cargo.toml) and stored data before changing formats. |
| `crypto-bigint 0.5.5` | 0387 | Trace which operations push signing uses through web-push, jwt-simple and elliptic-curve. Test delivery and subscription renewal with any upgrade. |

The [earlier dependency review](../../scripts/DEPENDENCY_AUDIT.md) records a different snapshot. Reproduce this comparison with a single checkout of the database, `cargo audit --db <checkout> --no-fetch --file <lockfile> --json` and `cargo tree --locked -i <crate>@<version>`. Refresh the database before planning remediation.

### Design and pilot features

Use the same dark-first shell, sidebar, market controls, themes, gil and quality cues across the site. Give each task its own working area. An item page prioritizes the next offer and exposes deeper history on demand. An analyzer keeps the ranking, units and applied filters visible while comparing rows. A list keeps progress, shortages and the destination visible across pages. Compact tables are optional and keep headings and item names pinned at phone widths.

Offer pinned comparisons, the compact cross-tool tables, hourly price charts and the split-world basket to testers first. Keep account, sharing, alert and recovery workflows available to everyone through the original client. Avoid redirecting a public bookmark to a different hostname.

## Topcoat browsing performance

On 2026-12-28 the [browser probe](../../integration/topcoat-browser-timing.cjs) compared two optimized Topcoat builds, starting from `5ebe5f65`. They shared a local synthetic market. Each cell shows median milliseconds before → after across seven runs per build, after priming both servers and alternating the run order. Chromium used a 10 Mbps download, a 2 Mbps upload and 75 ms latency. The phone was a 390 × 844 touch viewport on the same desktop CPU as the 1440 × 960 run. These are signed-out measurements on a shared build host with ads hidden and external requests blocked.

| Milestone | Desktop (ms) | Phone (ms) |
| --- | ---: | ---: |
| Filtered results to the item price | 304 → 87 | 289 → 87 |
| Back to the filtered row | 185 → 87 | 186 → 81 |
| Home first paint | 328 → 200 | 316 → 184 |
| Home load | 425 → 387 | 424 → 380 |
| Item price on a direct visit | 380 → 272 | 340 → 224 |
| Live price controls | 491 → 310 | 454 → 273 |
| Item load | 440 → 399 | 413 → 318 |
| Item Explorer load | 489 → 398 | 445 → 379 |
| First recipe profit | 424 → 292 | 368 → 252 |
| Recipe Analyzer load | 637 → 516 | 513 → 412 |
| Full recipe ranking ready | 1003 → 635 | 786 → 447 |
| Scrip Sources load | 556 → 489 | 452 → 351 |
| Full scrip ranking ready | 963 → 653 | 827 → 429 |

The first two rows start on a settled page. The click and Back each went from one new page request to zero. Both builds showed 866 gil for the NQ price and the first offer. Preparing pages moved work earlier, so the probe waited about 330 ms longer for network quiet before clicking.

To measure **early clicks**, the probe activated the item link as soon as the toolbar worked and the page had painted. On desktop the median time from click to price fell from 300 to 159 ms. On a slower 1.6 Mbps connection with 150 ms latency, the phone click reached the price in 413 ms, down from 650 ms. Allowing another 200 ms before the tap brought it to 227 ms, down from 534 ms. These tests used five runs per build. In seven runs on the slower connection with Chromium's fourfold CPU throttling, the immediate tap went from 847 to 445 ms.

The remaining rows cover **first visits** with an empty browser cache. Load means the browser's `load` event. Background work can continue after that, including the full ranking download. Across these five pages, the extra first-party transfer through network quiet was 81–135 KB per cold visit, including two or three speculative page reads. With Data Saver on, the browser skips idle page reads and keeps the paged analyzer.

On **repeat visits**, reload times ranged from 53 ms faster to 16 ms slower. After a return through a blank page, the desktop item price appeared 8 ms sooner, but the first recipe profit took 44 ms longer. The [measurement options](topcoat-beta.md#progressive-rendering) describe how to repeat the comparison.

### Beyond the five main pages

We also sampled 39 more signed-out URLs, including seven other analyzers, item tabs, job sets, guides and account entry pages. Each URL had three runs per build and viewport at the same network settings. First contentful paint and largest contentful paint improved on all 39 in both viewports. The median first paint gain across URLs was 124 ms on each. The load event arrived sooner on 36 desktop and 37 phone URLs. The biggest delay was 51 ms on filtered Explorer, which starts preparing the exact result early.

For signed-in visits we used the same [demo account](../../ultros/src/web/demo_account.rs) on both servers and checked the rendered records. Across 11 views of retainers, profile, gil history, lists, groups, alerts and settings, first paint and load improved on both viewports. The median load gain across those views was 107 ms on desktop and 105 ms on phone. Each had five cold runs per build and viewport. None issued a speculative page request.

With fourfold CPU throttling the gains were less consistent. First paint improved on 27 desktop and 33 phone URLs, and load improved on 20 and 22 respectively. All seven additional rankings were ready sooner on both. The median time spent in long tasks beyond their first 50 ms through network quiet rose from 86 to 177 ms on desktop and from 75 to 184 ms on phone. This includes work after the page becomes usable, such as switching from inline to cached styles.

The load event can also move later when chart work starts earlier. In seven paired visits to the desktop item page with fourfold CPU throttling, the price marker appeared in the SVG at 1,479 ms, down from 1,749 ms. The load event moved from 1,329 to 1,661 ms. With no CPU or network throttling, eleven paired visits showed the price at 180 ms on both builds. The chart marker went from 295 to 265 ms and load went from 218 to 318 ms.

## Current release measurements

Both local Windows builds used the same source, game data and optimized browser files. On the default build, the test-login and market-fixture routes returned 404. Plug-in pairing was disabled on that HTTP server. The separate test build exercised approval and disconnect over loopback. The two shared test replicas and the default build all passed the cookie rollout probe. Neither build was deployed.

### Time to a visible result

The [browser probe](../../integration/topcoat-browser-timing.cjs) alternated renderers on the same warmed server. Each figure is the median of five signed-out visits after warm-up. Chrome used 10 Mbps down, 2 Mbps up and 75 ms of added latency. External traffic and ads were blocked. Desktop was 1440 × 960. Phone was a 390 × 844 touch viewport on the same desktop CPU. These are local observations on a shared workstation. Small differences can change between runs.

Chrome timed the first visible digits, excluding the gil icon. Both clients showed **866 gil** for the cheapest NQ Iron Ingot and **79,709 gil per unit** for the top Blacksmith recipe, Engineer’s Supply Kit (44858), on this synthetic market. The recipe used listing prices for materials and revenue. The probe checked the item and profit again after the table settled.

| Result | Viewport | Renderer | Cold transfer | Cold JS | First visit (ms) | Return (ms) | Reload (ms) |
| --- | --- | --- | ---: | ---: | ---: | ---: | ---: |
| Iron Ingot | Desktop | Topcoat | 108.6 KB | 12.5 KB | 340 | 208 | 136 |
| Iron Ingot | Desktop | Classic | 5.34 MB | 26.2 KB | 404 | 148 | 156 |
| Iron Ingot | Phone | Topcoat | 106.7 KB | 10.6 KB | 340 | 204 | 156 |
| Iron Ingot | Phone | Classic | 5.34 MB | 26.2 KB | 420 | 144 | 184 |
| Recipe profit | Desktop | Topcoat | 145.9 KB | 17.7 KB | 348 | 216 | 152 |
| Recipe profit | Desktop | Classic | 5.22 MB | 26.2 KB | 372 | 156 | 144 |
| Recipe profit | Phone | Topcoat | 126.2 KB | 17.7 KB | 372 | 204 | 196 |
| Recipe profit | Phone | Classic | 5.22 MB | 26.2 KB | 384 | 180 | 180 |

Transfer includes the document and completed first-party resources. JS counts external JavaScript files. These visits cleared the browser cache before the first navigation, went through a blank page before returning and then reloaded in the same tab. Topcoat requested no WASM or game archive on either route. On desktop, classic transferred 3.78 MB of WASM and 1.21 MB of startup data on the first visit. Both clients already serve a readable price in HTML. The extra transfer matters more for later interaction than for initial visibility. For example, in the phone recipe test classic showed the profit at 384 ms and replaced the table with cards at 4,896 ms. The beta showed its phone layout at 372 ms.

The warm path depends on where a player starts. Classic reached a price sooner in all four returns through a blank page. Topcoat had the smaller cold download in every case. The reload results varied by page.

A separate five-visit series used a small same-origin text resource (`/robots.txt`) between visits, letting Chrome keep site-specific work without loading a second application page. Timing begins at the return navigation. The difference between these readings and the blank-page returns is one reason to track real user navigation separately.

| Return via same site | Viewport | Topcoat (ms) | Classic (ms) |
| --- | --- | ---: | ---: |
| Iron Ingot | Desktop | 136 | 148 |
| Iron Ingot | Phone | 140 | 148 |
| Recipe profit | Desktop | 148 | 180 |
| Recipe profit | Phone | 140 | 152 |

### From category results to an item

The [journey test](../../integration/topcoat-browser-timing.cjs) started on the settled Metal category with a world and an Iron Ingot search. It measured from link activation to visible text and then checked the world and query after going Back. The same five-run protocol and simulated connection apply here.

| Viewport | Renderer | New document | NQ summary (ms) | First offer (ms) |
| --- | --- | --- | ---: | ---: |
| Desktop | Topcoat | Yes | 272.4 | 272.4 |
| Desktop | Classic | No | 275.7 | 275.7 |
| Phone | Topcoat | Yes | 260.3 | 260.3 |
| Phone | Classic | No | 330.0 | — |

The desktop timings were very close. In the phone viewport, the beta exposed both prices at the same time. The first classic offer was below the fold. Its NQ summary was visible.

### Initial scripts by workflow

These are single cold visits in a 390 × 844 touch viewport. Chrome cleared its HTTP cache before each navigation. Counts include the modules loaded automatically by that page. First-party bytes include HTML, scripts, styles, fonts, icons and other completed resource requests. Ads were blocked. Each visit fit the viewport and completed without a WASM module or a game-data archive.

| Page | First-party bytes | JavaScript bytes | Scripts |
| --- | ---: | ---: | ---: |
| Iron Ingot | 119,636 | 10,616 | 1 |
| Iron Ingot basket for 11 NQ | 118,480 | 10,616 | 1 |
| NQ history against Faerie with a price goal | 136,631 | 15,947 | 2 |
| Blacksmith recipe ranking | 139,183 | 17,653 | 3 |
| Flip Finder, all trades | 141,489 | 17,653 | 3 |
| Shop | 140,105 | 35,239 | 6 |
| Compare trips | 138,615 | 35,239 | 6 |
| Craft | 125,720 | 27,112 | 5 |

The first five visits were signed out on the default build. The last three used a signed-in owner and the isolated three-row mixed-quality order. The six Shop scripts covered the shell, lists, inbox, progress recovery, collaboration and live updates. Opening a device list or choosing to save an offline copy loads the editor separately. The [trip tests](../../integration/topcoat-locked-trips.cjs) check that only an explicit comparison loads the device route solver, that count conflicts require a fresh decision and that a price refresh keeps the current plan until the replacement is accepted. An existing classic document can also require the document codec.

### Server delivery

The [HTTP comparison](../../integration/topcoat-timing.cjs) sent 80 uncompressed requests per path and renderer to the warm local server. Each batch had four concurrent requests. The first renderer alternated between batches. These times include receipt of the HTML on loopback. They exclude dependent files, browser work and the public proxy.

| Page | Renderer | First body p50 (ms) | Complete p50 (ms) | Complete p95 (ms) |
| --- | --- | ---: | ---: | ---: |
| Iron Ingot | Topcoat | 6.86 | 6.90 | 9.02 |
| Iron Ingot | Classic | 15.76 | 16.31 | 18.72 |
| Scrip Sources | Topcoat | 10.96 | 16.33 | 19.21 |
| Scrip Sources | Classic | 27.50 | 77.25 | 88.15 |
| Item Explorer, default | Topcoat | 4.35 | 4.39 | 5.76 |
| Item Explorer, default | Classic | 3.95 | 3.96 | 4.60 |

The default Explorer completed slightly sooner in classic. Scrip Sources and Iron Ingot both took less server time in Topcoat. The same probe also checked for separate decoded sections on the beta, using seven requests per route for each of identity, gzip, Brotli and Zstandard.

| First section → later section | Delivered in separate reads | Median lead across encodings |
| --- | ---: | ---: |
| Scrip Sources controls → results | 28/28 | 4.96–5.44 ms |
| Explorer research filters → market history results | 28/28 | 10.53–13.68 ms |
| Iron Ingot listings → seven-day history | 14/28 | 0.01–0.11 ms |

Separate reads can paint in one frame. For the cached item the sections arrived together with identity and Zstandard. The [verification checks](#verification) also cover a deliberately delayed trip quote, where controls remained usable while prices were pending.

<details>
<summary>Earlier release baseline before the analyzer, history and shopping changes</summary>

## How the measurements were made

The following measurements predate the current release tests. The market fixture also changed. Compare prices and times only within the same series.

The browser tests used a single local Windows release server, English, Gilgamesh, an isolated signed-out Chrome context for each renderer, the same seeded market and no third-party traffic. The Windows server used the system allocator without the Linux jemalloc profiling features. The optimized WASM client used the production panic settings and precompression. The symbol extraction step moved 79,130 function names into a separate map. The packaged classic client weighed 3,774,445 bytes with Brotli. The 36 Brotli and gzip files in the release package decoded to the exact 18 originals. Neither packaged WASM module contained a name section. The separately packaged editor scripts and styles also matched their sources. Timings are local observations. They do not include the production proxy, advertising, mobile hardware or production contention.

The [browser probe](../../integration/topcoat-browser-timing.cjs) warms the server and alternates the order of the two renderers. A cold visit starts with an empty browser cache. A return visit goes through a blank page in the same context unless marked as a same-site test. Reload is a same-tab refresh. Transfer includes the HTML and completed first-party resource requests. A desktop viewport is 1440 × 960. A phone viewport is 390 × 844 with touch emulation and the same CPU. The limited network uses 10 Mbps down, 2 Mbps up and 75 ms of added latency.

The [resource check](../../integration/topcoat-page-idle.cjs) waits for response bodies, 550 ms of quiet and a browser frame with fonts ready. It checks for more activity after that frame. This catches chart fonts requested during a long layout. A new navigation clears cancelled requests from the previous page. After a cached API response that permits stale-while-revalidate, Chrome can emit a separate background refresh with no completion event. The probe excludes that matching background request from its wait. It still waits for every fetch made by the document. The byte totals use browser navigation and resource timing, so they describe traffic attributed to the page and can omit browser cache maintenance.

First contentful paint can be any content. Chrome Element Timing measures two distinct prices. **NQ summary** is the lowest normal-quality amount in the item summary. **First listing** is the unit price in the first offer row. A result is omitted if any measured visit lacked a visible value. The probe does not scroll a price into view. The beta’s appearance control and the Leptos hydration event are separate milestones with different meanings. Blocking time sums the duration beyond 50 ms for each long task through this quiet window. Layout shift is the largest session window observed during that visit.

Times below are milliseconds. Sizes use decimal units. A dash indicates an unavailable or inapplicable measurement. These [commands](topcoat-beta.md#progressive-rendering) reproduce the probes.

### First visit

Each row is the median of five visits after a warm-up. Scrips and Explorer used the local desktop. Scripts count transferred JavaScript resources and exclude WASM, game archives and inline code in the HTML. First paint means first contentful paint throughout.

| Page | Renderer | Transfer | Scripts | First paint | NQ summary | First listing | Blocking | Shift |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| Iron Ingot · desktop · 10 Mbps | Classic | 5.33 MB | 26.2 KB | 452 | 452 | 452 | 159 | 0.0017 |
| Iron Ingot · desktop · 10 Mbps | Topcoat | 107.8 KB | 12.5 KB | 380 | 380 | 380 | 0 | 0.0015 |
| Iron Ingot · phone · 10 Mbps | Classic | 5.33 MB | 26.2 KB | 432 | 432 | — | 150 | 0.0149 |
| Iron Ingot · phone · 10 Mbps | Topcoat | 105.9 KB | 10.5 KB | 368 | 368 | 368 | 0 | 0 |
| Iron Ingot · desktop · local | Classic | 5.33 MB | 26.2 KB | 208 | 208 | 208 | 171 | 0.0063 |
| Iron Ingot · desktop · local | Topcoat | 107.8 KB | 12.5 KB | 160 | 160 | 160 | 2 | 0.0015 |
| Scrips | Classic | 5.18 MB | 26.2 KB | 208 | — | — | 196 | 0.0117 |
| Scrips | Topcoat | 142 KB | 16.4 KB | 148 | — | — | 0 | 0.0181 |
| Explorer | Classic | 5.23 MB | 26.2 KB | 124 | — | — | 78 | 0.0015 |
| Explorer | Topcoat | 134.9 KB | 10.5 KB | 140 | — | — | 0 | 0.0236 |
| Iron Ingot · phone · local | Classic | 5.33 MB | 26.2 KB | 232 | 232 | — | 183 | 0 |
| Iron Ingot · phone · local | Topcoat | 105.9 KB | 10.5 KB | 132 | 132 | 132 | 0 | 0 |

### Returning to Iron Ingot

| Viewport | Network | Renderer | Return transfer | Return NQ | Return listing | Reload transfer | Reload NQ | Reload listing |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| Desktop | 10 Mbps | Classic | 95.4 KB | 160 | 160 | 35.5 KB | 160 | 160 |
| Desktop | 10 Mbps | Topcoat | 15.5 KB | 236 | 236 | 15.5 KB | 156 | 156 |
| Phone | 10 Mbps | Classic | 95.4 KB | 172 | — | 35.5 KB | 192 | — |
| Phone | 10 Mbps | Topcoat | 15.5 KB | 244 | 244 | 15.5 KB | 172 | 172 |
| Desktop | local | Classic | 37.1 KB | 92 | 92 | 35.5 KB | 84 | 84 |
| Desktop | local | Topcoat | 15.5 KB | 160 | 160 | 15.5 KB | 80 | 80 |
| Phone | local | Classic | 37.3 KB | 88 | — | 35.5 KB | 104 | — |
| Phone | local | Topcoat | 15.5 KB | 132 | 132 | 15.5 KB | 84 | 84 |

Classic pre-renders a readable price. On the limited desktop connection its hydration event arrived at 4,605 ms. The beta toolbar was enabled at 357 ms. These events cover different functionality. The first visible price is a better shared measure.

Both clients displayed **866 gil** for a normal-quality Iron Ingot. At 390 × 844, classic put the NQ summary about 768 pixels from the top. Its first listing began around 893 pixels, below the viewport. The beta put the summary at 408 pixels and the first listing at 709 pixels. The missing phone listing times in classic reflect that layout. The summary timing still counts.

The limited desktop cold visit favored Topcoat by 72 ms. On a return through a blank page, the beta took 76 ms longer even though both first-byte medians were within 1 ms of 78 ms. The same-tab reloads differed by 4 ms. A separate run before adding the NQ summary observation found a 60 ms gain on the cold listing and a 60 ms loss on the return. In both runs the beta transferred about 98% fewer bytes on a cold visit.

The final browser series ran separately from the builds with over 33 GB of free memory throughout. In the earlier run, available memory briefly fell below 10 MB. Scrips shell paint favored classic by 16 ms then and Topcoat by 60 ms in the final run. Explorer shell paint favored classic by 16 ms in both. Use the table for scale and test with real traffic before promising specific paint times.

### Why the previous page matters

On a separate pass at 10 Mbps, Chrome visited the same origin’s `/robots.txt` between item loads. This avoids opening another Ultros app page and its resources. The test waited for a quiet connection, then navigated directly to the item. The measured interval begins at the second item navigation. On desktop the NQ summary took 156 ms in Topcoat and 156 ms in classic. At phone width the same price took 152 ms and 156 ms respectively. Each result is the median of five returns after warm-up.

A separate diagnostic trace followed the desktop renderer process across three returns per client and path. Via `about:blank` Chrome changed process on all three Topcoat returns and retained it on all three classic returns. The beta spent 37–45 ms on layout including 20–24 ms shaping text, compared with about 6–10 ms on layout in classic. Through the same site both clients retained their processes. The beta spent about 5–6 ms on layout. Process reuse varies by browser, tab and state. These observations help explain why the direct return and the next click inside Ultros deserve separate measurements.

### Time to a usable analyzer result

A Blacksmith ranking used listing prices for both revenue and cost on Gilgamesh. The minimum profit was one gil. Both clients ranked Engineer’s Supply Kit (item 44858) first at **4,693 gil profit per unit**. The probe measured the first visible paint of that number and verified the item and value after loading. Each series used five measured visits after warm-up. The phone figures are medians. The desktop figures give the lowest and highest medians across three series, or a single value when they agreed.

| Viewport | Network | Renderer | Cold transfer | Cold paint | Cold profit | Return profit | Reload profit |
| --- | --- | --- | --- | --- | --- | --- | --- |
| Desktop | 10 Mbps | Topcoat | 143.2 KB | 384–392 | 384–392 | 248–268 | 168–172 |
| Desktop | 10 Mbps | Classic | 5.19 MB | 420–436 | 420–436 | 160–184 | 180–188 |
| Phone | 10 Mbps | Topcoat | 123.6 KB | 380 | 380 | 240 | 224 |
| Phone | 10 Mbps | Classic | 5.19 MB | 396 | 396 | 160 | 176 |
| Desktop | local | Topcoat | 143.2 KB | 160–168 | 160–168 | 164–176 | 84–116 |
| Desktop | local | Classic | 5.19 MB | 160–172 | 212–244 | 188–196 | 188–208 |
| Phone | local | Topcoat | 123.6 KB | 168 | 168 | 172 | 136 |
| Phone | local | Classic | 5.19 MB | 132 | 200 | 208 | 192 |

Across three desktop series at 10 Mbps, the beta saved about 5 MB. It painted the first profit 36 to 44 ms earlier in paired cold runs. Classic returned through a blank page faster in all three series. The browser had to initialize less code on the beta, but the render work still depends on the page, layout, client cache and connection.

Using the same-site text page for the return at 10 Mbps, the median time to the same 4,693-gil profit was 164 ms in Topcoat and 176 ms in classic on desktop. At phone width the respective times were 156 ms and 192 ms. This additional five-visit series per viewport uses the same settings and excludes the intervening text navigation.

On the phone viewport at 10 Mbps, classic showed the number at the right edge of the first table at 396 ms, then replaced the table with cards at 4,832 ms. A separate check delayed the WASM request to verify that the earlier table was visible. The beta displayed the mobile layout at 380 ms and kept it in place. These observations are specific to the tested 390-pixel viewport. The same column could be clipped on a narrower screen.

Earlier tests during compilation had reload times that differed by over a second. The three desktop series in the table above ran separately from builds with more than 35 GB of available memory throughout the analyzer probe. Their medians for limited-network reloads fit into a 20 ms band across both renderers. Timings on physical devices and under real load remain open.

### From a filtered category to a price

Both clients started on the same settled Metal category with a world and search query. The probe activated Iron Ingot, measured across any document load and went Back. It checked the same unit price on both clients and restored both URL filters. Each row reports the median of five visits.

| Viewport | Network | Renderer | New document | Click to NQ summary | Click to first listing | Unit price |
| --- | --- | --- | --- | --- | --- | --- |
| Desktop | local | Classic | No | 329 | 329 | 866 gil |
| Desktop | local | Topcoat | Yes | 100.3 | 100.3 | 866 gil |
| Phone | local | Classic | No | 265.8 | — | 866 gil |
| Phone | local | Topcoat | Yes | 84.4 | 84.4 | 866 gil |
| Desktop | 10 Mbps | Classic | No | 350.3 | 350.3 | 866 gil |
| Desktop | 10 Mbps | Topcoat | Yes | 288.4 | 288.4 | 866 gil |
| Phone | 10 Mbps | Classic | No | 384.5 | — | 866 gil |
| Phone | 10 Mbps | Topcoat | Yes | 280.5 | 280.5 | 866 gil |

From a filtered category at 10 Mbps, the beta reached the NQ price about 62 ms sooner on desktop and 104 ms sooner in the phone viewport. Those links stayed within the same site. The beta loaded a new document while classic changed the page in place. The earlier run under variable memory pressure also favored the beta by 80 ms on desktop. Revisit the blank-page return and the in-site activation separately when optimizing navigation. A fast page transition for one does not predict the other.

### Where the savings come from

The [classic startup check](../../integration/game-data-startup.cjs) confirmed that Leptos already uses a reduced startup archive and fetches some localized details later. On a cold desktop item visit it transferred 3.77 MB of WASM and 1.21 MB of startup records. These two requests account for roughly 93% of the first-party transfer. The equivalent server-rendered view requested neither. Its HTML body was 15.2 KB after encoding, with 12.5 KB of external JavaScript transferred.

- Eligible documents use server HTML and ordinary links and forms. The client loads separate modules for charts, lists, analysis, history and ad behavior. The shell reuses a versioned icon sprite and draws its list disclosure chevron in CSS, which avoids a fallback symbol font during layout. History fetches public item names in blocks of 128 on demand.
- Eight analyzers partition ranked results before sorting the visible page. Flip Finder applies the ROI cap before its bounded trade checks. A gathering-only Scrips query skips the market snapshot. A full CSV export does more work than a page request, with two concurrent exports allowed per web replica.
- World and quality filters, pagination and navigation remain usable with scripts disabled. The optional controls for saved views, list edits and chart inspection need JavaScript.

The cold item, Scrips and Explorer checks fail if Topcoat requests a startup WASM module or game-data archive. The separate device editor is available on demand. The release test build's device module was 594,418 bytes with Brotli. Packaging it separately keeps that cost out of ordinary market visits. Its local recovery behavior has a separate browser suite.

The native market comparison chooser now sizes the closed control from its selected value. A Chrome trace had shown font fallback and layout work for off-screen names in the menu. With JavaScript disabled the keyboard still selected among 150 entries without changing the width of the control. The full list remains in the document.

In the optimized server, versioned public workspace scripts, styles and the icon sprite reuse compressed responses by encoding. All 47 served workspace scripts and styles decompressed to the exact source bytes with Brotli. The shell, grid, fields, analyzer and icon assets also round-tripped under gzip and Zstandard. The item document stayed private. A cold server can still spend time generating an asset’s first compressed copy.

## Server work and progressive delivery

The [HTTP probe](../../integration/topcoat-timing.cjs) used a warm keep-alive connection, no response compression and no subresources. First body is the first nonempty chunk. Heading, price summary, listings and chart record when each marker became readable. These seven-request medians are independent. The estimated gzip column uses the complete HTML.

| Page | First body | Heading | Prices | Listings | Chart | Complete | HTML | Gzip estimate |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| Home | 3.9 | 3.9 | — | — | — | 10.2 | 41.1 KB | 8.8 KB |
| Iron Ingot | 6 | 6 | 6 | 6 | 6.1 | 6.1 | 67.1 KB | 14.8 KB |
| Regional item | 11.3 | 11.3 | 11.3 | 11.3 | 11.3 | 11.4 | 69.8 KB | 14.9 KB |
| 7-day history | 5.2 | 5.5 | 5.5 | 5.5 | 5.6 | 5.6 | 66.4 KB | 13.6 KB |
| Scrips | 5.7 | 5.7 | — | — | — | 12.5 | 70.9 KB | 12.2 KB |
| Explorer | 2.9 | 2.9 | — | — | — | 3.1 | 70.6 KB | 12.9 KB |
| Explorer search | 3.5 | 3.5 | — | — | — | 3.6 | 25.6 KB | 5.8 KB |
| Item category | 3.1 | 3.1 | — | — | — | 3.2 | 64.7 KB | 12.3 KB |
| Lists | 2.9 | 3 | — | — | — | 3 | 24.2 KB | 5.5 KB |

### Four concurrent requests

Twenty batches per client after warm-up give 80 observations per client for each route. The clients alternated. The classic document can defer work to the browser and subsequent calls. These figures measure only initial document delivery.

| Page | Renderer | First p50 | First p95 | Complete p50 | Complete p95 |
| --- | --- | --- | --- | --- | --- |
| Iron Ingot | Classic | 14.16 | 16.69 | 14.72 | 16.87 |
| Iron Ingot | Topcoat | 6.06 | 10.22 | 6.17 | 10.28 |
| Scrips | Classic | 20.3 | 27.04 | 52.47 | 74.86 |
| Scrips | Topcoat | 8.01 | 11.97 | 13.01 | 17.22 |
| Explorer | Classic | 4.13 | 5.7 | 4.14 | 5.71 |
| Explorer | Topcoat | 4.59 | 7.05 | 4.61 | 7.09 |

With four requests in flight, median completion for Iron Ingot was 6.17 ms in Topcoat and 14.72 ms in classic. For Scrips it was 13.01 ms and 52.47 ms. Basic Explorer took slightly longer in Topcoat at 4.61 ms compared with 4.14 ms. Explorer with history in the next test does more work. Monitor latency by route, the database pool, market-service latency and exports under a realistic mix. These numbers cannot predict production throughput.

### When the second section becomes readable

Each row uses seven requests after warm-up. Scrips and Explorer start with filters, then send the results. The seven-day item page sends listings before chart history. The lead is the median of paired times. The last column counts requests where the first marker decoded in an earlier read. A single read can contain more than one server write.

| Page | Encoding | First section | Second section | Median lead | Separate reads |
| --- | --- | --- | --- | --- | --- |
| Scrips | identity | 6.14 | 12.09 | 5.61 | 7/7 |
| Scrips | gzip | 13.4 | 16.13 | 2.64 | 7/7 |
| Scrips | Brotli | 6.77 | 13.54 | 4.51 | 7/7 |
| Scrips | Zstandard | 12.15 | 15.75 | 3.6 | 7/7 |
| Explorer with history | identity | 12.18 | 21.85 | 9.15 | 7/7 |
| Explorer with history | gzip | 12.08 | 20.85 | 8.68 | 7/7 |
| Explorer with history | Brotli | 15.35 | 24.31 | 8.16 | 7/7 |
| Explorer with history | Zstandard | 14.82 | 23.2 | 8.07 | 7/7 |
| 7-day history | identity | 5.35 | 5.36 | 0.01 | 2/7 |
| 7-day history | gzip | 6.49 | 6.77 | 0.16 | 7/7 |
| 7-day history | Brotli | 8.83 | 8.94 | 0.24 | 7/7 |
| 7-day history | Zstandard | 6.74 | 6.75 | 0.01 | 0/7 |

Across four encodings, all 56 responses for Scrips and Explorer with history delivered the controls before the results. Median leads ranged from 2.64 to 9.15 ms. In the cached item tests the largest median lead was 0.24 ms. A chart arriving in a separate read can still appear in the same frame as the listings. A separate test holds the later section pending and checks the early markup and script before releasing it. In a second test with a separate market service, all 56 Scrips and Explorer requests again decoded filters before results. The median lead for each route and encoding ranged from 6.36 to 30.95 ms. The cached item’s median lead remained below 1 ms with every encoding. Confirm the same delivery at the public proxy before promising earlier results to users.

</details>

## Verification

### Analyzer, history and offline list follow-up

All results in this section use local test accounts and synthetic listings and sales. The [ranking probe](../../integration/topcoat-rankings.cjs) read each row of the hydrated classic grid, then followed the server-rendered pagination links to the end. With pricing, ranking and the sparse-world check enabled, **21,954 row comparisons passed across 38 configurations and nine tools**. The same checks passed on the default build with test authentication compiled out. The table counts each configuration once, so a recipe or a trade can appear more than once. The probe checks item IDs, order and the displayed metrics defined for each report. It normalizes the typographic minus and classic’s dash for a change of less than 0.05% in Trends. For time-dependent daily profit projections, it reads Topcoat before and after the classic grid and checks that the classic value falls within the observed interval. It adds no extra tolerance. These results apply to the tested configurations.

| Analyzer | Configurations | Rows compared |
| --- | ---: | ---: |
| Recipe Analyzer | 9 | 5,646 |
| Flip Finder | 3 | 5,446 |
| Vendor Sell | 5 | 4,863 |
| Trends | 4 | 1,506 |
| Vendor Resale | 2 | 1,373 |
| Venture Analyzer | 3 | 1,199 |
| Scrip Sources | 5 | 875 |
| Leve Analyzer | 4 | 560 |
| FC Crafting | 3 | 486 |

- **Fresh market.** A further run on the default build used the [reproducible fixture](topcoat-beta.md#repeating-the-pricing-checks) with two new databases, 104,785 listings, 19,588 sales and no accounts. The [loader](../../ultros-clickhouse/examples/topcoat_market.rs) used the normal sale backfill, hourly buckets and all four pricing windows. The signed-out browser suite passed on that market with the same comparison counts in all 38 configurations. A second invocation refused to reuse the databases and left the row counts unchanged. These tests compare both clients on a given market. The script does not prescribe the correct ranking or freeze the system clock.
- **Build checks.** The root `./check_ci.sh` passed with 3,466 tests and 122 ignored. The JavaScript suite passed all 273 tests. The optimized Topcoat runs used `./scripts/run_e2e.sh` with device lists, the cookie gate, seeded prices and full ranking checks. The signed-in run also used test login and local plug-in pairing. External requests were blocked. Ordinary Topcoat views loaded without the classic WASM client or its startup archive.
- **Classic loading.** The optimized [ad preference check](../../integration/ad-preference-hydration.cjs) changed ad visibility in both directions between receiving the page and starting hydration. The application reused the initial ad slots, updated the preference and remained interactive. The [device list check](../../integration/device-build-prices.cjs) also covered typing and pressing Enter before the initial load completed. The classic route sweep passed all 57 desktop and mobile visits on both builds. The ad test intercepted third-party requests. The [disposable-account check](../../integration/delete-account.cjs) now captures the real response before the browser can discard it during the home-page navigation. Repeating it eight times with reads delayed by up to 800 ms preserved the JSON, redirect and cookie checks.
- **Client packages.** The optimized browser build used Rust’s immediate-abort setting. The [symbol tool](../../wasm-symbols/src/main.rs) moved 79,175 function names into the separate error map. The classic WASM module was 3,783,934 bytes with Brotli. The on-demand offline editor was 594,858 bytes. Neither included a name section. All 36 compressed copies decoded to their 18 originals, including the editor’s separate modules and styles.
- **Priced lists.** All 12 [acceptance suites](../qa/lists-priced-acceptance.md) passed on the isolated market. They exercised account and device pricing, keyboard access, exact account identities, the offline companion and reconnection. A final database check found zero listings, lists and retainers. The local test build used base commit `dccab88dd` with uncommitted changes. Its Windows server SHA-256 started with `114600df7f4a903e`. The matching client hashes started with `588e9abdceec852a` for WASM and `c47a2296c720ced8` for JavaScript. These hashes identify the files tested locally.
- **Replica checks.** Two optimized web servers shared the same disposable account and market database. A third used a separate market reserved for the purchase fixtures. Each served the expected 49 embedded workspace scripts and styles. For each of the 18 client assets the uncompressed, gzip and Brotli responses matched the files on disk and carried the expected cache policy. The [rollout check](../../integration/topcoat-rollout.cjs) passed nine document checks on each shared replica, including the original renderer, the opt-in renderer, a saved palette, a translated page and the one-visit fallback.
- **Incomplete prices.** On Adamantoise the [sparse market test](../../integration/topcoat-price-signals.cjs) found 186 fully priced Blacksmith recipes and 1,459 more when partial costs were included. Missing input prices, a missing sale and an observed zero have different effects on profit ranking and minimum filters. The beta shows complete estimates first. Select **Include partial estimates** to reproduce the classic treatment of missing ingredients. An omitted ingredient can inflate the reported profit. A blank minimum can show a craft cost with no recorded sale. A minimum of zero requires a priced sale.
- **Pricing work.** A before-and-after comparison against the same market returned identical bodies for eight workshop exports and 44 stock-adjusted crafting estimates. The exports covered listing and sale-average pricing at four scopes. The estimates covered 11 items, both qualities and both crystal settings. Only the selected items are requested when the market service supports that lookup and the set fits within 512 IDs. Measure production latency separately.
- **Item history.** [Paired comparisons](../../integration/topcoat-comparison.cjs) and [chart navigation](../../integration/topcoat-chart.cjs) covered native links and script-assisted inspection. Checks included a shared time grid, price goals, differences at the last common observation, single-market density, quality, keyboard selection, previous and next readings, dates, the Back button and a 320-pixel viewport. [Stock-aware baskets](../../integration/topcoat-basket-stock.cjs) covered partial and full supply from stock, restoring the original plan, world exclusions and keeping quantities from inventory out of shared links.
- **Whole-stack planning.** The [shared planner](../../ultros-frontend/ultros-calc/src/list_routes.rs) considers each stack for any order it can fill, never more than once. The [priced shopping check](../../integration/topcoat-priced-shopping.cjs) uses the same isolated PostgreSQL fixture as [priced list acceptance](../qa/lists-priced-acceptance.md). A unit estimate of 121 gil for eight units required 160 gil in whole stacks. Excluding the first world left one unit short in the unit estimate. Buying the available stacks cost 136 gil and left four units missing because three surplus units belonged to quality-specific rows. No tax, travel charge or NPC supply is included.
- **Progressive trips.** A separate local check held the listing-table read open in the isolated test database. Chrome showed **Compare trips** and allowed a change to the travel selector while the market query was still waiting. When the query resumed, the 160-gil quote arrived with the disclosure still open and the unsaved selection intact. This worked with and without JavaScript at a 390-pixel viewport. A regular Shop request still reads the necessary prices before sending its estimate.
- **Independent calculation.** A local reference enumerated every assignment for 40,000 generated markets with two to seven listings, one to five worlds and up to three orders for the same item. It compared the remaining quality-specific units, remaining flexible units and gil cost. The old allocation left an avoidable shortage in 492 of the first 20,000 cases and paid more for the same coverage in 1,796. With joint allocation, all 40,000 matched. The [unit tests](../../ultros-frontend/ultros-calc/src/list_routes.rs) keep a smaller exhaustive check of 80 combinations, a concrete shortage and overpayment, an alternative on a closer world, unavailable listings and a bounded fallback. This does not establish global optimality for large orders or every combination of stops.
- **Live prices.** The isolated fixture sent its own committed listing changes through the server’s event bus. The browser observed real WebSocket frames. An open quote stayed at 56 gil until the shopper requested a refresh, then updated to 76. Shop received the neighboring world’s removal and ignored two removals on an excluded world in the same data center. A normal-quality listing on the item page changed from 10 to 30 gil and disappeared. Its HQ alternative remained filtered out and the original sales chart stayed mounted. The external ingest service was disabled.
- **Mixed qualities.** An order of two HQ, two NQ and three flexible units fits into a 136-gil trip in the home data center after the price change. Against the prior build, the browser check caught one surplus unit and a shortage on the flexible row at exactly that outlay. The current trip assigns the two-unit NQ stack to the NQ row and the three-unit NQ stack to the flexible row. Both interfaces covered all seven units. Expanding to the region lowered the splittable unit estimate to 126 gil. It did not reduce the whole-stack price.
- **Small screens.** With a three-row account list at 390 × 844, the first item started 844 pixels down before the compact controls and 657 pixels down afterward. Its count and Save button now fit above the bottom navigation. The [phone check](../../integration/topcoat-batch.cjs) taps the item count and verifies the keyboard path and the actual position of the first Save button at 320 and 390 pixels. The item jump also works with scripting off. A stress check with long item and list names and large totals found no page overflow across nine widths from 320 to 1,360 pixels.
- **Account shopping.** The owner and the other shopper used separate local web replicas with the same disposable database. The checks also ran with an optimized build for the owner and a development build for the other shopper. [Concurrent shoppers](../../integration/topcoat-collaboration.cjs) exercised drafts, interrupted saves, duplicate retries, independent conflicts, manual resolution, pauses, account switches, revocation and role changes. The [project test](../../integration/topcoat-project-counts.cjs) changed recipe demand while the shopper was disconnected. The beta held the old count for review. Dismissing the last pending count with Enter restored keyboard focus to the corresponding item. Another 57 normally ignored tests passed against disposable PostgreSQL. These covered group roles, list sharing, concurrent document updates, the authorization matrix and notification delivery between replicas. Reading one projected row, its document version and the current grant used one SELECT.
- **Offline reopening.** The [device copy check](../../integration/topcoat-device-copy.cjs) disconnected the origin for both the page and its service worker. The copy preserved 52 rows, quality and price goals. A purchase survived a second offline reload. The original account list remained unchanged.
- **Accessibility.** Targeted automated WCAG A and AA probes reported no violations in 67 scoped checks. These included 32 checks of Shop, the world breakdown, travel controls and whole-stack quotes at 320, 390, 640 and 1,280 pixels in dark Ultros and light Ishgard. Changing themes with reduced motion enabled and a closed disclosure had left prices in the old text color. Reopening the breakdown passed an additional 72 contrast checks across all 12 palettes in both modes at three widths. The other 35 covered the shopping page and dialog, row reviews, filters, saved progress, column widths, paired prices and candles, stock-aware basket, Leve, Venture and Scrip views. Widths ranged from 320 to 1,360 CSS pixels. The [palette check](../../integration/topcoat-themes.cjs) also passed 336 combinations covering 12 palettes, both modes, two viewport sizes and seven views. The [column test](../../integration/topcoat-widths.cjs) exercises a landscape phone with just 360 pixels of height. It requires the user to be able to reach each width field. Manual keyboard checks and a real device are still useful.

<details>
<summary>Earlier release and development checks</summary>

### Earlier release and development baseline

All market and account checks used disposable data. The fixture included local PostgreSQL listings and ClickHouse sales for Iron Ingot, different quality levels, multiple markets, recipes, currency rewards, outlier cases, missing prices and private retainer records. There was no live Universalis websocket ingestion.

- The root `./check_ci.sh` gate passed. The deterministic Rust runs reported 3,434 passes and 122 ignored tests. The JavaScript regression suite passed all 271 tests. The route inventory is checked against the router.
- The development build (`cargo leptos build` with test features) and optimized client and server builds succeeded. The local Windows builds still report warnings in the patched reactive graph, generated fields for `MarketPriceControls`, the debug-only use of `WebState` in the item card handler and missing OpenSSL debug symbols at link time. The optimized binary omitted test authentication and the localhost plug-in exception.
- Six normally ignored tests also passed separately against isolated PostgreSQL databases. These covered list authorization and revocation, connected plug-in flows, private retainer preferences, legacy retainer responses, cross-replica wakeups and the exclusive worker lease. The 1,001-list fixture needed one directory query and two reads for the authorized detail and its items. The ClickHouse pulse tests covered rollup refresh and all five dashboard categories.
- `./scripts/run_e2e.sh` in Topcoat mode passed on a seeded development server with test authentication, local plug-in support, device editing and classic pricing comparisons enabled. It checked the renderer, the absence of the global WASM and game pack on ordinary beta paths, native links and forms, shared views, cookie round trips, chart navigation, list changes, group permissions, account switching, local recovery and simulated ads.
- The same release server passed both the signed-out Topcoat and classic suites. Classic covered 57 route visits plus focused checks for eager search, startup data, NPC maps, item layouts, analyzer URL and grid state, crafting, shopping and list recovery. Using `ITEM_ID=5057 REQUIRE_MARKET_DATA=1` made the history and expansion probes mandatory. The checks covered every guarded width from 390 to 2560 pixels. Listings expanded from 10 to 42 rows and history from 10 to 105.
- A separate [classic history check](../../integration/market-history.cjs) passed on Iron Ingot with nonlocal traffic blocked. It covered all four chart modes, candlesticks, listing floors, percent overlays, grid mode, shared custom date ranges, keyboard and touch controls, a narrow layout and a simulated listing-history outage.
- On the earlier dashboard run, three mobile screenshots took the full 60-second retry path despite readable pages. A network trace showed a completed cache read and a subsequent HTTP 200 background request that Chrome still counted as open. The [classic navigation helper](../../integration/classic-navigation.cjs) now waits for the hydration event in each new document. The dashboard then checks the requested values. All eight screenshots took 14.3 seconds total in a focused run. A held background request did not block capture. Missing hydration, a 503 response and a wrong renderer were each detected without a second navigation.
- A second local release setup used **two web replicas and a separate market service**, with no bot or live ingest. The [rollout probe](../../integration/topcoat-rollout.cjs) caught the deliberate mismatch midway through enabling cookie mode. Both replicas passed all nine checks with the gate off, with cookie mode active and again after rollback with the beta preference still set. One replica also passed the default-on matrix. Both served exact gear totals, the seeded listing, history and analyzer pages through the market service. The browser suite on this split setup matched 88 visible recipe rows and 75 visible trades including rank. The trade checks also matched total result counts on all three filter sets. A mock of the older market API separately confirmed that the new web client can select prices from the old columnar snapshot on a 404 and rejects an unavailable snapshot.
- The [complete ranking check](../../integration/topcoat-rankings.cjs) exposed a navigation error after the first 200 trades. Page 5 of **All trades** stopped at the boundary for Quick picks, even with 1,196 matches. The test reproduced the cutoff on the older build. On the corrected build it reached all 30 pages of that scan. Quick picks still ended at the verified 200.
- A second check stopped overriding the recipe warning setting. Classic and Topcoat both displayed 1,729 Blacksmith listing estimates by default and 1,728 with **Hide flagged prices** enabled. Using a seven-day low sale price with a one-gil profit minimum gave 32 results. Leaving the minimum blank added 1,402 recipes with no observed output sale. Costs were visible and the price, profit and return were missing. All 1,434 rows matched in profit and cost order. A minimum of zero still required a priced result. The CSV check left sell price, tax, profit, profit per day and return empty for a Bronze Hatchet with an 18 gil craft cost. Reversing profit order also kept every unpriced recipe last.
- For a thinner market, the Adamantoise world had only 42 listing records. With purchases on that world and sales estimated from its data center, the beta showed 70 recipes with complete material prices and a way to inspect 1,263 more. Classic includes all 1,333 by default. The beta requires an explicit choice to include partial costs because omitted materials can inflate profit. The warning and missing-input count follow the row into the export. Filtering out fully priced rows still reported the correct number of available estimates. With scripts off at 320 pixels, the 44-pixel links kept the buying scope and job and reset pagination both ways.
- With `TEST_PRICING=1 TEST_RANKINGS=1 TEST_SPARSE_WORLD=Adamantoise`, the signed-in development suite and signed-out optimized release suite each read 7,962 recipe rows across nine configurations and 2,054 trade rows across three. That is 203 recipe pages and 52 trade pages. These are observations across filters, with some items counted more than once. The comparison scrolls the original virtualized grid and follows the beta’s own links to the last result. Counts, displayed prices and ranks matched for equivalent settings. Trades also matched on quality, source and return. A typographic minus was normalized before comparison.
- The [rate estimate](../../ultros-frontend/ultros-calc/src/flip.rs) uses recent sales when the seven-day rollup is missing. Its [elapsed time](../../ultros-frontend/ultros-calc/src/analysis.rs) can change while scrolling the other client. Between the two beta reads, 58 daily profit projections changed in the development run and 10 in the release run. In both runs every classic projection fell within the corresponding observed interval. The check accepts no additional tolerance. Estimates, prices and ranks can change on a live market.
- The [ad placement test](../../integration/topcoat-ads.cjs) reproduced an extra mid-page banner at a width of 1536 pixels. The beta’s centering style took precedence over the shared visibility rule. Separate wrappers now keep those concerns independent. At 1536 and 1920 pixels the desktop rail replaces the banner. At 1352 pixels collapsing the sidebar also makes that switch. The bottom rectangle remains available. With a stub loader the test exercised the settings link using Enter and Escape, and checked that the dismiss button stayed inside the viewport. Live AdSense delivery still needs verification. A separate comparison checked slot IDs and dimensions on eight pages at three widths. The home, item, seven-day item history, recipe, help, currency and gear pages matched without JavaScript. The classic vendor page needed hydration before its slot appeared. After loading, all 24 comparisons matched.
- All 13 Samurai gear sets had the same prices on a direct classic load, a client navigation and a script-free beta load. The [gear regression probe](../../integration/jobset-card-hydration.cjs) now uses the detail URL as its key. A new level chip had caused the old test to compare unrelated sets with the same piece count. Missing cards, duplicate keys and missing price labels now fail the test. A second fixture varied the quality and pricing of 12 pieces. Independent database sums matched the displayed totals. Item level 770 showed 33,642 gil for the cheapest mix and 35,505 for all HQ. Item level 740 showed 30,514 gil for the cheapest mix and 3,926 gil for the two of ten pieces with HQ listings.
- The [native pager](../../ultros/src/topcoat/column_controls.rs) preserves the search, market, ranking and columns when jumping through an analyzer, Item Explorer or Currency Exchange. With scripts off, the test reached the last page, followed Previous and kept the selected filters. Targeted browser checks also reached Flip Finder page 30, Explorer page 422 and Currency Exchange page 3 directly with scripts on and off. Controls fit on one line at 320 CSS pixels with 44-pixel touch targets.
- The locale checks rendered the same item under all seven supported choices, testing the language link, saved language and browser header in order of precedence. All 21 responses used the expected locale and localized item title. English used Topcoat. The other six locales (German, French, Japanese, Korean, Simplified Chinese and Traditional Chinese) kept Leptos. This checks fallback and data selection. It does not constitute translated Topcoat coverage.
- The nine analyzers’ 28 starting views opened using the server renderer. Older grid preferences no longer redirect the job gear pages or currency directory. The Trends chart can be hidden separately from the price comparison. Tests cover its accessible summary, visible-page export and omission from the full numeric export.
- At 390 and 1360 CSS pixels, opening the 26th result on page three of Item Explorer and going Back restored the selected item, exact table and window scroll positions, query and keyboard focus. Dense tables also passed native checkbox, pinned column and keyboard sort-link checks at 320 and 390 pixels.
- Targeted automated WCAG A and AA checks found no violations in the tested dense Recipe Analyzer, Item Explorer and Currency Exchange views at 320 and 1360 pixels, the tested Trends layout at 390 and 1360 pixels, and the partial-cost Recipe Analyzer view at 320, 390 and 1360 pixels. All 12 palettes passed [automated contrast and preference checks](../../integration/topcoat-themes.cjs) on Iron Ingot, Scrips, Item Explorer and the list directory in both light and dark mode at 390 and 1360 pixels. These 192 checks used reduced motion to sample stable colors. Include a physical phone, keyboard-only navigation, screen readers and returning accounts in the pilot.

</details>

## Labs release rehearsal · 2026-12-16

The release branch incorporates production through `a6df3cc24`. The two web processes shared an isolated market service, PostgreSQL and ClickHouse. The test market had 19,588 synthetic sales. The server now reads Flip Finder quality and cross-world weekly chart data through the market service. Confirm all services have the new image before enabling Labs.

- The [rollout probe](../../integration/topcoat-rollout.cjs) checked 13 documents per gate, including Settings, fallback, cookies, cache policy and sidebar exit. The disabled gate also rejected all six attempts to change preferences with the opt-in cookie set to either value.
- The [Labs browser test](../../integration/topcoat-labs.cjs) switched in both directions without JavaScript, exercised the phone drawer, switched back from Japanese, and checked stale tabs and the one-visit override. Back, Forward and reload kept an explicit exit in classic. The signed-in test checked that changing renderer preserved the session and preferences. Focus and accessibility checks covered the switch at 320 and 1,360 CSS pixels.
- The optimized classic suite passed all 57 desktop, phone and wide route visits and its follow-up tests. The [theme check](../../integration/topcoat-themes.cjs) included Labs and passed 384 combinations. External ad traffic was blocked. Verify real ad fills on the deployed site.
- The root CI gate passed 3,540 tests with 128 ignored. All 273 JavaScript regression tests passed. The Windows server used the system allocator. The Linux Docker job builds with production allocator and profiling features. Local builds that call Cargo directly must set `LEPTOS_OUTPUT_NAME=ultros` **at compile time** so the classic bootstrap requests the same file that the packaging step writes.

## Shopping trips and table controls · 2026-12-16

The [isolated shopping check](../../integration/topcoat-priced-shopping.cjs) uses a separate, disposable database. The [locked trip cases](../../integration/topcoat-locked-trips.cjs) exercise purchases, undo, offline conflicts, a changed stack between preview and confirmation, lost write access and live revocation from a second browser session. A device quote sends the market and public item IDs. The solver runs in a worker and sees the private counts locally. An account quote reads the shared list after checking the viewer and version.

For the [grid checks](../../integration/topcoat-grid.cjs), use the [seeded market](topcoat-beta.md#repeating-the-pricing-checks) with `TEST_SPARSE_WORLD=Adamantoise`. A filter for required travel must return rows when only a different world has the materials. Compare the same time range with and without JavaScript. The [width checks](../../integration/topcoat-widths.cjs) cover all three table families, explicit and automatic minimum widths, cancellation, touch targets and overlay spacing at 320 and 768 pixels. The [saved view check](../../integration/topcoat-saved-views.cjs) changes the selling world and checks the source independently.

The [ranking comparison](../../integration/topcoat-rankings.cjs) now adds five filter cases to the 38 above. The two clients agreed on all 697 additional rows in the local market. This included 126 Blacksmith recipes on Adamantoise with required travel. The [palette check](../../integration/topcoat-themes.cjs) also hovers a recipe caption while resizing so a second hover tint cannot quietly reduce contrast.

The automatic enrollment lock remains in place. These tests do not exercise a second physical device, real Discord membership changes or live ad delivery.

## Go-live decision

1. **Deploy with the gate off.** Record the current image digests, drain one web replica at a time and verify both current and archived package assets. The pilot needs no new database pool, new host, OAuth redirect or cookie migration.
2. **Enable cookie mode on both replicas.** Confirm the default, opted-in and opted-out responses, including `Cache-Control: private, no-store`. Compare the same streamed document at each origin and at the public edge. Verify filled and empty AdSense slots, anchor dismissal, opt-out and the ad-free consent flow with the deployed configuration.
3. **Compare returning accounts before increasing exposure.** Monitor first-byte and completion latency, error and fallback rates, database and market-service demand, ranking discrepancies, list reconciliation and permission changes. Use the same markets and time windows. Diagnose price or access differences before increasing exposure.
4. **Retain a quick rollback.** Disable the gate on both replicas if needed. Keep the previous assets and stored preferences. Consider a default switch only after the remaining language, editor and legacy-query paths have an agreed level of coverage.
