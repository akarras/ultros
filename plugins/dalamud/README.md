# Ultros for Dalamud

One plugin with browser-approved account access, item listings/recent sales, shared lists, game-chat notifications, and private retainer syncing. Standard connection permissions and the listing uploader are enabled by default. The C# plugin and shared Rust document implementation live in this repository; no separate distribution repository is required.

## Install

The plugin is an experimental Labs feature and has not completed in-game testing. Enable **Dalamud game plugin** under **Settings → Labs** on the website to show its navigation, installation guide and Labs announcements. Discovery links also require an enabled backend and an available package; opting in never advertises a missing installation. The toggle defaults off and is saved for this browser. Turning it off hides those entry points. `/plugin/verify` and `/plugin/devices` always work, because the game opens them for someone who already has the plugin, possibly in a browser that never saw the setting.

For a published release, visit **https://ultros.app/plugin/** for availability and setup. The backend serves a [Dalamud custom repository](https://dalamud.dev/plugin-publishing/custom-repositories/) at **https://ultros.app/api/v1/plugin/repository.json**. Add that address under Dalamud Settings → Experimental → Custom Plugin Repositories, then install **Ultros** in `/xlplugins`. Open `/ultros` and connect using browser approval. The repository remains empty until an operator publishes a compatible release.

For migration from the development prototype, disable every old Ultros dev-plugin entry before installing. The internal name is now **Ultros**, so this is a fresh plugin installation and needs a new connection. Preserve any unsynchronized local work before removing old files. Website lists and retainer registrations stay with your account.

## Retainer listings

The **Retainers** tab shows your uploaded selling lists together, grouped by character and retainer, with item, quality, your unit price, the cheapest other listing, quantity, total, and the last upload time. **Cheapest other** is the lowest same-world, same-quality price that is not yours, checked one retainer at a time while the tab is open; it is yellow when someone is cheaper. Narrow windows use compact rows so item names and prices remain readable. **Refresh** reloads the saved snapshots without blanking existing rows. A successful new upload updates the visible list immediately. **Open on Ultros** opens the website's complete private/public view.

Visit a summoning bell and open each retainer's **Markets** window to capture its full selling list. Confirmed price edits, including unchanged prices, produce a new snapshot after a fresh game response and stability check. Upload and delete controls live in one table under **Uploads**: this game client, then each character, then each retainer. The plugin does not suggest selling prices or automate game actions; use the game's market data and your preferred price tools. Older plugin versions can still use the legacy price-lookup API.

Retainers follow the website's saved order within each character. The **Ultros** shortcut on the summoning-bell window refreshes missing retainers in one click. Its menu also offers **Use in-game order**, which saves the current bell order on Ultros and in the plugin without changing other characters' assignments or relative order. Display-order maps are bounds/uniqueness checked; an incomplete map cannot be saved as an order.

Under **Uploads**, uncheck a retainer to disable it. Disabled retainers stop accepting uploads and disappear from the plugin's normal listing view, website All Listings, and retainer undercut lookups. Their registration, ordering and snapshots remain available; enable them again to restore their saved listings. **Show disabled retainers** lets you inspect retained snapshots. Availability is a separate observation from the last bell visit and never automatically disables a retainer.

## Live lists and shortcuts

The active list subscribes to bearer-authenticated, list-scoped WebSocket change notices from the same list-document event bus used by the website. Notices trigger the existing durable HTTP sync; they do not replace the CRDT merge, checkpoint or recovery protocol. Wakes are coalesced, subscriptions are fenced to their account/device/list instance, reconnects catch up immediately, and periodic HTTP reconciliation remains available if the stream or server feature is unavailable. The UI reports **Live updates** or **Periodic refresh**.

`/ultros` opens the window. Add a page (`/ultros gil`, `lists`, `retainers`, `market`, `alerts`, `settings`) to go straight there, or an item name (`/ultros grade 8 dark matter`) to search the market. The plugin installer's settings cog opens **Settings**.

In **Settings → In game**, turn off **Show item right-click shortcuts** to hide all Ultros item-menu actions, or turn off **Show the Ultros button at summoning bells** to hide the bell header shortcut. **Show today's gil in the server info bar** is off by default. Under **Settings → Alerts**, turn off **Print alerts in game chat** to suppress every `[Ultros]` chat line while keeping history in the **Notifications** tab (and optional popups/sounds independent). These preferences take effect immediately so streamers or players who want zero visible in-game UI can hide every surface individually.

## Build and load

Requires Windows, PowerShell 7, .NET 10, the repository's Rust toolchain with the `wasm32-wasip1` target (`rustup target add wasm32-wasip1`), and Dalamud API 15 references. The SDK normally finds them in the XIVLauncher Dalamud dev directory.

~~~powershell
pwsh -File ./plugins/dalamud/build-plugin.ps1
# Release with explicit localhost support:
pwsh -File ./plugins/dalamud/build-plugin.ps1 -Configuration Release -EnableLocalhost
# Optional references: -DalamudHome 'C:\path\to\Dalamud'
# Managed-only iteration without recompiling Rust WASM (when Rust code and ABI are unchanged):
pwsh -File ./plugins/dalamud/build-plugin.ps1 -Configuration Release -EnableLocalhost -KeepInstalledNative
# Validate a complete release without changing the development installation:
pwsh -File ./plugins/dalamud/build-plugin.ps1 -Configuration Release -StageOnly
~~~

The script compiles `ultros-list-doc-ffi` to `wasm32-wasip1`, validates its memory cap and WASI import allowlist while translating it into the pure-managed `UltrosListDoc.WasmIL.dll` assembly, tests in a separate staging directory, then updates **artifacts/dalamud/dev/Ultros.dll** and **artifacts/dalamud/dev.zip** on every build. The development path stays fixed for Dalamud hot reload. Debug includes localhost support; ordinary Release accepts only the fixed production origin.

`-KeepInstalledNative` validates and reuses the installed `UltrosListDoc.WasmIL.dll` when iterating purely on C# UI code. Because the runtime loads `UltrosListDoc.WasmIL.dll` from memory into a collectible `AssemblyLoadContext`, no native DLL is shipped and the file on disk is never locked during updates or reloads.

Add the printed Ultros.dll path under **Dalamud settings → Experimental → Dev Plugin Locations**, enable **Ultros**, and run **/ultros**. **/ultroslab** opens the local merge experiment in localhost-enabled builds only. Keep every packaged DLL/JSON together, including `WebAssembly.dll`, `UltrosListDoc.WasmIL.dll`, and `capture-compatibility.json`. Use this fixed `/dev/` path throughout iteration.

Rebuild in the same configuration for C# iteration; the script publishes dependencies and compatibility metadata before replacing the watched plugin DLL. On plugin unload, `Native.Shutdown()` disposes the active WASM linear memory and unloads its collectible `AssemblyLoadContext` cleanly.

## Game patch maintenance

Whenever updating game-data pins or regenerating packs, check stable Dalamud too.
Required SDK/API, reference and game-reader compatibility changes are part of that
maintenance work. This check does not change the live Dalamud installation:

~~~powershell
# Read-only check of official stable Dalamud against installed development references:
pwsh -File plugins/dalamud/check-updates.ps1
# Download a consistent stable distribution into an empty, separate directory:
pwsh -File plugins/dalamud/check-updates.ps1 -DownloadReferences -ReferenceDirectory artifacts/dalamud/stable-references
pwsh -File plugins/dalamud/build-plugin.ps1 -Configuration Release -StageOnly -DalamudHome artifacts/dalamud/stable-references
~~~

The checker pins metadata and ZIP to one official stable distribution commit,
compares its API with the SDK pin, and checks the downloaded assembly version.
API migration, stale references and unavailable upstream metadata fail the check.
Record the Dalamud version, client-struct SHA-256 and staged build result with the
game-data update. Same-API releases can change client structs, so use a fresh full
package build rather than replacing compatibility metadata. The Windows `Dalamud`
workflow performs this check/build on plugin and game-data changes. It does not
publish a release or establish in-game/Wine compatibility.

For the browser/device flow on an isolated `test-auth,plugin-localhost` server,
enable `RUN_DALAMUD=1` in `scripts/run_e2e.sh`. This runs the full device flow,
including rotation, disconnect and denial. When validating a published release,
also set `EXPECT_PLUGIN_RELEASE=1` so an empty repository fails.

`RUN_DALAMUD_ENDPOINTS=1` runs the destination-removal browser checks, including
duplicate labels, confirmation/cancellation, narrow layout and token revocation.
Run it against a fresh test server separately from `RUN_DALAMUD` when WSL or other
loopback forwarding collapses the QA source addresses into one pairing quota.

## Gil ledger in game

The **Gil** tab shows the same ledger as **Gil History** on the website, newest first and grouped by day, with character and type filters. Changes that have not synced yet appear on top as **Waiting to sync**. Without a connection, or on a server without the `gil-ledger` feature, it shows this PC's latest 200 changes. Charts, item search and older history stay on the website.

At a summoning bell, the **Ultros** menu shows what each retainer sold **since your last visit**. When you leave the bell, one chat line gives the total with a link that opens the ledger. Turn that line off with **Print sales in chat after a summoning bell**.

## Retainer sales in Gil History

With gil sync enabled, visit the bell to record each retainer’s balance. A linked
sale notification supplies the item and net proceeds while you play. Opening a
retainer’s **Markets** window updates their private listings if listing uploads
are enabled. When missing stacks account for the balance change, the website
labels those sales **Inferred from listings**. Before it syncs, the Gil
tab shows the balance change per retainer.

Only structured sale details go to the private gil ledger. No chat text or
buyer names are sent. A balance change can cover several sales. The ledger
groups them by the date the balance was observed and keeps unmatched gil as
**Unidentified retainer sales**. Opening the same window again cannot add gil.

### Verifying View sale history

The native history observer is disabled until a game build and client-struct
hash have been verified together. The [history response layout](https://github.com/jkleinne/ascended-ledger/blob/a5c67ddceb78859b699732845ad5f56ec1e3ed2f/AscendedLedger/Services/RetainerHistoryEntry.cs)
is independent of the SDK. Before adding a pair to `RetainerHistoryCapture.Verified`,
verify the function signature, calling convention, 8-byte header and 20 slots of
52 bytes against that build in game. Check empty and full histories, identical
stacks, HQ, the after-fee amount, UTC time, switching retainers and opening
history twice. Confirm the ledger upgrades a matching notification in place.
Leave the reader disabled on any mismatch.

## Privacy and history

A status line above the tabs says whether the game is connected and offers the one action that helps. **Settings → Connection** has the rest, including what the connection may do. The Discord name is masked and its account ID is hidden until **Show account** is checked. Leaving Settings, closing the window, disconnecting or changing account/device hides them again. While a connection waits for approval, only the first half of its code is shown, enough to match it with the approval page. The whole code needs **Show the whole code** or **Copy code**, because anyone who sees it on a stream could approve it with their own account.

**Notifications** supports **Delete** per notification and confirmed **Clear history** for entries currently shown. This removes only this game client's saved history; alert rules and website history remain. Deletions survive reload and suppress pending chat delivery and repeated server deliveries. **Mark read** remains a separate action.

On the website, **Alerts → Endpoints → Remove game client** removes an old destination and revokes its connected device. Other destinations and alert rules stay available.

## Publish a release

The single version source is `Directory.Build.props`: `UltrosPluginVersion`, a four-part numeric version (`major.minor.patch.revision`), with `UltrosPluginReleaseNotes` for the installer changelog. Feature additions increment minor; compatible fixes increment patch. Protocol 1 and native ABI 2 are separate compatibility contracts and change only when those contracts change.

The Docker workflow prepares the Windows package before building the web image. New versions get a clean full Release build, regression checks and a `dalamud-v<version>` GitHub prerelease containing `Ultros.zip` and `release.json`. PR builds validate and stage packages without publishing. Later web builds reuse the published bytes and preserve older version directories in the image. Changed package inputs (including root dependency/toolchain configuration) or stable Dalamud references require a version bump; the workflow fails with guidance instead of silently shipping an old package or replacing immutable bytes.

For ultros.app, merge to `main` and let the Docker workflow publish `ghcr.io/akarras/ultros:main`. Watchtower on the production host follows that image. Do not manually restart/recreate the container or copy files into it. The runtime image enables the plugin endpoints and includes the validated release directory. Verify the release, repository and ZIP after Watchtower updates it; website discovery remains behind Labs.

The image uses `ULTROS_PLUGIN_KEY_FILE=/app/analyzer-data/plugin-keys.json` on the existing persistent data volume. First startup generates two independent cryptographically random keys and atomically saves an owner-only file; subsequent starts reuse it. Preserve and back up this file with the volume: losing the identity key or changing the production origin orphans private identity registrations. Invalid/inaccessible files fail closed without overwriting them. Supplying both explicit environment keys overrides file-backed keys; supplying only one is rejected. Plugin keys are separate from the website cookie key and never baked into the image.

For a separately managed server, the manual packaging path remains available:

1. Update the version, metadata and player changelog, run the root `./check_ci.sh`, and commit the release sources.
2. Run `pwsh -File plugins/dalamud/build-plugin.ps1 -Configuration Release -PublishRelease`. This builds/tests a fresh native library, checks managed/native versions and emits an immutable ZIP plus metadata under `artifacts/dalamud/releases/<version>/`. It also runs the native shadow-copy update test. Localhost-enabled, dirty-source and reused-native builds cannot be published. Publishing does not replace the live development installation.
3. Copy the complete version directory to the release volume, then atomically replace `current.json` last. Mount that volume read-only in the web container and set `ULTROS_PLUGIN_RELEASE_DIR` to its container path. Keep old version directories for immutable download URLs.
4. Check `/api/v1/plugin/release`, `/api/v1/plugin/repository.json` and the advertised ZIP. The index includes the source commit, SHA-256, byte size, protocol, native ABI and Dalamud API level. Reusing a version with different package content is rejected; bump the version instead.
5. Keep the website behind its default-off Labs toggle while testing. Mark plugin announcements with `labs: true` and link them to `/plugin` so they follow the opt-in and do not light the public what's-new badge. Public setup requires enabled connections and a published download; localhost testing can use a development build without publishing.

Set `ULTROS_PLUGIN_MINIMUM_VERSION` (default `1.0.0.0`) when a release must replace older clients. Every game API request carries `X-Ultros-Client-Version` and `X-Ultros-Protocol-Version`; missing, malformed, old or incompatible values receive HTTP 426 with an update address. These labels are compatibility checks; scoped bearer authentication remains required independently. Capabilities, installation downloads and revocation remain available to outdated clients. Publish a usable release before raising the minimum.

## Localhost mode

Use a development database and the normal Ultros environment configuration:

~~~powershell
pwsh -File ./plugins/dalamud/serve-localhost.ps1 -Port 8080
~~~

This enables server feature plugin-localhost, sets ULTROS_PLUGIN_ENABLED=true, and binds to loopback. In the plugin's **Settings**, enable **Target localhost development server**, enter the exact origin (such as http://localhost:8080), save, and reload. Hostname and port must match the server's HOSTNAME. Production and localhost have different credential/cache namespaces.

On the local website, enable **Settings → Labs → Dalamud game plugin** before opening the guide. This browser preference controls website discovery; the server's plugin flag, published package and scoped device grants still control API availability and access.

Optional server switch **-TestAuth** enables the repository fixture login. On an isolated local server, visit /test/login?user_id=7777777777777&username=LocalPlayer&redirect=/plugin/verify to bypass Discord. Otherwise use ordinary Discord login. The helper does not change your database or Discord configuration.

Raw server runs default to disabled connections. Enabling ULTROS_PLUGIN_ENABLED=true requires HTTPS HOSTNAME and either a persistent ULTROS_PLUGIN_KEY_FILE or both stable 32-byte hexadecimal ULTROS_PLUGIN_PAIRING_KEY and ULTROS_PLUGIN_IDENTITY_KEY secrets. The production Docker image supplies the enabled flag, package location and persistent key-file path. Localhost derives separate origin-bound development keys from the existing cookie key. Preserve the identity key across deployments.

## Website setup guide

Open **/plugin/** on the same Ultros server as the game client. **/plugin/verify** handles connection review; **/plugin/devices** manages and disconnects clients. These pages use the website layout, with ads and analytics disabled while connection controls are open. Topcoat (`ultros/src/topcoat/plugin.rs`) is the primary version of all three; the classic Leptos routes remain until the migration ends.

Development ZIPs stay local. The web server advertises only indexed release packages from `ULTROS_PLUGIN_RELEASE_DIR`; it never accepts a client-supplied filesystem path. Localhost defaults to `artifacts/dalamud/releases`. An unavailable or incompatible release produces an empty repository and no advertised download.

## Try it

1. **Connect:** choose **Connect** in the status line. The browser opens the approval page straight away; compare the account and the first half of the code, then approve once. Permissions are chosen on that page in four groups (shopping lists, retainers, gil and alerts), all on by default, with **Choose separately** for a more limited connection. **Settings → Change permissions** opens the same page later, and the current connection keeps working until you approve. For phone sign-in, expand **Approve on a phone or another PC**, then explicitly show or copy the code. After a lost sign-in, **Reconnect** asks for the same permissions, and connecting the same account keeps the client's alert rules. The direct link uses its own 256-bit fragment token, distinct from polling/access/refresh credentials. The website removes it from the address bar immediately and preserves the request across login with an encrypted HttpOnly cookie. Links expire after five minutes and stop working after approval or decline. Extra permissions require browser review. Revoke clients at /plugin/devices.
2. **Market:** right-click an item or recipe and choose **Search Ultros** for the game window, or **Open Ultros website** for the browser. **Add to [active list]** adds one item with any quality and opens the list for feedback. The Market page offers instant click-to-load item search with game icons, resolved world names, HQ/NQ filtering, sortable listings with totals, cheapest NQ/HQ and recent-sale summary cards, an **Open on Ultros** button, and quality/quantity add-to-list controls. Without a writable selection, adding opens Lists so you can select a list or allow list editing with **Change permissions**. A queued add stays bound to the account/device/list shown when its menu opened. Search only offers marketable items (ItemSearchCategory is nonzero); the in-game Search Ultros shortcut is hidden for nonmarketable items. The price zone defaults to the current world's region, falling back to the home region; enter a different region/datacenter/world to override it. Purchases stay manual.
3. **Lists:** create an **online list** on Ultros, or choose **Make online** for a device list. The **Active list** selector shows your current list. An existing Cart is selected by default (your own Cart takes priority); later selections are remembered per account/profile/origin. Add items by name or ID, filter completed rows with **Hide acquired**, track overall progress, and click any item to open it directly in **Market**. Concurrent Acquired deltas add; Need is last-writer-wins. Numeric edits commit on Enter or leaving the field. Market estimates auto-refresh using the website's shared Rust calculator (allowing partial stacks), show per-row costs, and populate the **Shopping Route** view grouped by world with inline purchase buttons.
4. **Retainers:** after approving registration, visit a summoning bell to save observed retainers automatically. A persistent saved count confirms registration; if some are still missing, a **Save … retainers** button appears for an immediate retry. This creates missing retainer records and groups them under the unverified character in the website's normal Edit, All Listings, and Undercuts views. Existing verified assignments and market metadata are preserved. Observed identities have their own namespace and do not verify Lodestone ownership.
5. **Uploader:** the local uploader is on by default once packaged reader compatibility and the game build are verified. First registration enables a character's uploads, so after browser approval you can open a retainer's selling list without extra opt-ins. Upgrades also enable untouched old defaults: a local uploader without a game-build pin, and a registered character whose upload preference is still at epoch zero. Explicit local and character pauses are preserved; the controls are under **Retainers → Uploads**, and Settings also offers diagnostics. After a game update, one **Resume** button covers uploads, gil tracking and list progress. The window's initial setup/data update, market inventory updates, and closing the price editor trigger capture; responses received just before the window becomes readable or registration finishes are briefly retained for that same character/retainer/object. A full loaded container, matching roster count, and 500 ms of stable data are still required, including after a price-only change or confirmation of an unchanged price. Polling unchanged memory alone never sends another snapshot. Uploaded rows appear in your website listing views as **Awaiting confirmation**, with the capture time. They stay private; only Universalis writes public listings. Matching public stacks observed at or after the game capture replace pending rows one at a time; older public rows cannot confirm a fresh upload. A fresh, loaded empty list clears the previous private view. Capture status distinguishes missing updates, incomplete counts, invalid prices and unchanged snapshots. Status changes also appear in the Dalamud log without raw game IDs or credentials.
6. **Notifications:** messages appear in game chat with an **[Ultros]** prefix. Settings offers Echo, System messages or Notices, an optional popup, and optional sound effects 1–16 with a local test. Enable that category in the desired game chat tab's filters. **Notifications** retains recent messages, test alerts, read markers and deletion controls. Acknowledgment and marking the website inbox read are separate actions.

After pairing, a bearer-authenticated SSE connection wakes the durable notification fetch immediately for events on that server. It reconnects automatically; scoped HTTP fetch/ack and 60-second polling recover missed or cross-instance signals. Unpaired clients do not open a notification stream. Remote list changes still poll up to 60 seconds; local edits sync immediately.

### Optional inventory progress

In Settings, enable **Mark items acquired on your list as you get them** for the active writable list. It defaults off, requires matching packaged client structs, and waits for **Resume** after a game build change. A complete, stable snapshot of player bags, crystals, armoury and equipment establishes the baseline; existing items are not counted. Later positive net gains fill exact-quality rows first, then any-quality rows, up to each row's remaining need. Bag/equipment moves do not count, and consumption does not reduce progress. Transfers from retainers/saddlebags into the tracked inventories count as incoming items.

Changing list/account/character, disabling the option, loading incomplete inventory or entering recovery discards the old observation context and queued work. Deltas run on the same background document worker as manual edits and use the CRDT acquisition counter. Inventory snapshots and character identifiers remain in memory; only matching list progress is saved/synchronized. Transient gains consumed between stable observations can be missed; manual progress controls remain available.

## Credentials and saved work

- Discord credentials never enter the plugin. Access tokens stay in memory. Rotating refresh tokens use verified Windows CurrentUser DPAPI and a user-only directory ACL. Wine/unverified storage uses memory only unless the player turns on **Stay signed in after restarting the game**, which keeps the refresh token in an ordinary file (owner-only where the file system supports it) and says so next to the setting. DPAPI does not isolate credentials from other code running as your OS user or inside the game.
- Refresh expires after 30 idle days/90 absolute days. If the server cannot be reached or a refresh answer is lost, the client keeps its sign-in and tries again: the server accepts the previous refresh token for up to an hour, as long as the one that replaced it was never used. Reuse after that revokes the connection. Tokens never enter URLs, logs, Rust, clipboard or plugin configuration.
- Each simultaneous game process needs its own connection. Exclusive locks protect credentials/documents; a second game client says so and offers **Use a separate connection**, which it then remembers. Connected carts are keyed by origin, profile, account and list. Server authorization is checked again for every operation.
- Rust owns recovery; C# writes atomic checkpoints before sending pending work or resuming recovered edits. Save failure pauses edits/sync. Disconnect waits for unsaved work to save; if storage is still unavailable, the connection and live document stay open for retry. Connection replacement also saves before releasing the old document, and hides it from the new session while waiting. Recovery conflicts retain both copies; **Keep server copy** backs up the original local document. Explicit list permission denial removes its cached checkpoints; login/network failure preserves unsent work.
- Uploads are private, consent/revision checked and receipt-idempotent. Transient failures retry the same receipt/body while Markets stays open, with backoff; only server-confirmed rows are suppressed as unchanged. Permission/consent/revision denials require a fresh selling-list update. Open All Listings/Undercuts pages check for private captures every five seconds while visible, alongside existing public market events. The in-memory capture queue holds at most 10, expires after 10 minutes and is invalidated when the visit/module stops. Raw content IDs are HMACed before database storage and never persisted in a local upload queue.
- Notifications are delivered at least once. A crash around toast acknowledgment can repeat one. Alert acceptance and destination queues commit together; external destinations retry transient failures.
- The local lab saves Cart A under merge-lab-carts/PROFILE/cart.loro. Peer B is scratch state. cart.loro.before-merge preserves the previous cart; unload retries dirty saves and attempts .unsaved-recovery. Restore backups with the plugin unloaded.

## Limits and validation

ABI 2 uses checked integer handles, immutable responses, bounded WASM linear memory (128 MiB hard ceiling) and an allocation-free close export. Rust traps inside the managed WASM-to-IL module throw a catchable `.NET` `RuntimeException`, fence stale handles by generation, and reset cleanly to a fresh instance without crashing the game process.

Both `ultros-list-doc` and `ultros-list-doc-ffi` deny production Clippy lints for
`unwrap`, `expect`, explicit panic/todo/unimplemented/unreachable, unchecked
indexing/string slicing, arithmetic side effects and process exit. The shared
document crate forbids unsafe code; FFI/WASM buffer boundary operations require explicit
unsafe blocks and safety comments. Native C ABI builds still refuse `panic=abort`,
while the shipped `wasm32-wasip1` target runs inside managed WASM trap isolation.
Root `./check_ci.sh` runs native lints and tests, and `build-plugin.ps1` additionally
gates `ultros-list-doc-ffi` under `cargo clippy --target wasm32-wasip1 --lib -- -D warnings`.

Three narrowly scoped, documented `expect_used` exceptions retain existing
infallible APIs: the legacy `new` and trusted `from_rows` constructors (fresh
attached maps with the pinned Loro), and integer-only postcard version-map
serialization into a growable buffer. Native initialization uses `try_new`;
production row import uses `try_from_rows`, which propagates errors and rejects
duplicate keys. These lints do not inspect dependency internals or prove freedom
from every possible panic. Dependency unwinds still rely on the ABI catch boundary.

Resource guards include 8 MiB snapshots, a 32 MiB decompression budget, 16 MiB per decoded block and 100,000 retained operations. Local edits are checked before mutation, so accepting an edit cannot create a checkpoint that exceeds those limits. Undo reserves conservative capacity and can refuse before consuming its step. Clean, exactly acknowledged history compacts at 50,000 operations and waits for durable storage before edits resume; pending work is preserved. There is no lifetime peer-count ceiling and causal identities are never discarded. Encoded transport limits still apply, including 8 MiB of base64 causal-version text and a 24 MiB combined native/plugin list-sync envelope. Other plugin HTTP responses remain capped at 12 MiB. The browser realtime WebSocket permits a 24 MiB aggregate message or single frame for the combined list-sync envelope; the separate alerts WebSocket is unchanged. The pinned decoder checks growth before extending buffers. The 256-row soft add/lab-import cap does not prevent reopening existing merged/undo states.

Connected document/HTTP/disk work runs on one background worker. Game memory is copied on the framework thread. The local merge lab remains synchronous.

The release ships 100% pure managed .NET IL inside Dalamud's .NET 10/CoreCLR process (no native DLL); see [document runtime portability](PORTABILITY.md). Capture checks the packaged client-structs hash and pauses after a game build change until the player chooses **Resume**.

If capture reports **Dalamud client structs changed**, rebuild with `-DalamudHome` pointing at the installed Dalamud version, then load the new package. A Dalamud update can invalidate an older package even if the game build is unchanged. Keep the generated compatibility file with the DLLs; replacing only that file would bypass the check without rebuilding the reader.

~~~powershell
dotnet run --project plugins/dalamud/Ultros.Lists.Smoke -- --client-only
# test-auth localhost server + exact packaged native directory:
dotnet run --project plugins/dalamud/Ultros.Lists.Smoke -- --http http://localhost:8080 C:\path\to\package
$env:BASE_URL='http://localhost:8080'
node integration/dalamud-device-flow.cjs
~~~

Run the required root ./check_ci.sh after code changes. PostgreSQL integration tests require an explicitly isolated test URL; see ultros-db/src/plugin/tests.rs.
