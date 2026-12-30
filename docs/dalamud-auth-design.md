# Ultros game connections and token security

Updated 2026-12-29. This describes the connected implementation and its limits, rather than an independent security certification. Setup lives at `/plugin`; installation/release instructions are in [the plugin README](../plugins/dalamud/README.md).

## Browser login and game approval

Discord OAuth signs the player into the website. The plugin never receives Discord credentials, a Discord client secret or the website session cookie. It receives a separate, scoped Ultros grant after browser approval.

1. The plugin creates a short-lived challenge with a label and requested scopes. The server returns a high-entropy polling credential, a separate 256-bit browser-selection credential and a short matching code.
2. The complete URL uses `/plugin/verify#pair=…`. Its fragment is removed with `history.replaceState` before app startup and exchanged through a same-origin POST for an encrypted, five-minute HttpOnly cookie. It is not a polling/access/refresh credential. Browser sign-in and explicit approval are still required.
3. A phone can use the bare verification page and short code instead. The code fingerprints the longer selection credential; it is not used as an access token. Challenges expire after five minutes and consume once.
4. The browser checks the signed-in account, requested scopes and matching code. Cookie/account binding, exact Origin, CSRF proof, a selected challenge and a single-use approval nonce protect approval. Selection cannot change accounts or scopes during redemption.
5. The plugin redeems the polling credential through a POST body. Approval/redemption and refresh rotation are transactional; replay does not mint a second credential family.
6. The game shows only the first half of the matching code until the player asks for all of it. Half is enough to compare with the approval page, and a full code visible on a stream could be approved by a viewer with their own account.

Only approve a request started in your own game. A label and matching code do not prove that arbitrary client software is trustworthy. The complete-link/manual-code interaction follows the purpose of [RFC 8628 §3.3.1](https://www.rfc-editor.org/rfc/rfc8628.html#section-3.3.1), with a separate high-entropy browser-selection credential.

The setup, consent and client-management pages (Topcoat, with the classic Leptos versions until the migration ends) use the normal site shell with third-party scripts omitted, a restrictive CSP and private/no-store responses. Consent secrets live in client-side resources/actions, not SSR resources, browser storage or URLs. Pairing links use a dedicated launcher because Dalamud's general link helper can log a failed URL.

## Credentials and storage

- Opaque access/refresh credentials have separate kinds, random identifiers and random secrets. The server stores validation digests rather than usable token secrets and checks the current account/grant, scope, expiry and revocation state.
- Access credentials stay in memory and expire after fifteen minutes. Refresh credentials expire after thirty idle days and ninety absolute days. Refresh rotates credentials; reuse revokes the family, with one exception for a lost answer. If the replacement was never used, the previous refresh credential is accepted again for up to one hour after rotation; the unused replacement is then revoked, so only one credential of the family stays usable. The server advertises this as `refresh-recovery`. A client that gets no answer keeps its credential and retries with it. Against a server without the feature it still attempts revocation and asks for reconnecting.
- Verified Windows storage protects refresh credentials with CurrentUser DPAPI and a current-user-only directory ACL. Ordinary plugin configuration and support exports contain no token. Wine or unverified storage uses memory-only credentials and reconnects after restart. There, and only there, a player can opt in to **Stay signed in after restarting the game**. That writes the refresh credential to an ordinary file, owner-only where the file system supports it, and the setting says that other programs running as the same user can read it and use the connection until it is disconnected. Turning the setting off, disconnecting, or running with protected storage deletes the file.
- Profiles use exclusive locks. A second game process waits, explains why, and offers its own profile, which gets its own approval. Files are partitioned by origin/profile/account/list so reconnecting another account cannot send the prior account's saved work.

The dedicated HTTP transport disables cookies and automatic redirects and uses ordinary TLS validation. Production builds target the fixed HTTPS Ultros origin. Explicit developer builds can target loopback HTTP in a separate credential namespace; use an isolated development database. Deployment keys for pairing and private game identities are separate, stable secrets. Preserve the identity key across deployments.

Authorization, cookies, raw credential responses, pairing credentials and launch exceptions must stay out of diagnostics. Error formatting is deliberately generic at transport/storage boundaries. Rust receives document operations and bytes, never account credentials.

## Authority and private game data

Notification delivery/read state, list reads/writes, retainer reads/registration/uploads, and gil tracking reads/writes (`gil:read`, `gil:write`) have distinct approved scopes. Dependencies are checked as a set (`gil:write` requires `gil:read`). The plugin requests all of them by default in one browser approval. The approval page and the game both present them as four groups (lists, retainers, gil and alerts); players can open a group there to grant less. Approved registration automatically saves observed retainers at a summoning bell. The local listing uploader defaults on only with verified reader compatibility, and registration enables uploads for a new character or an untouched epoch-zero preference. Local settings with no saved game-build pin also adopt the new default. Explicit pauses are preserved, and the local/per-character pause controls and consent epochs still apply. Existing limited grants require browser reauthorization to add scopes.

Gil tracking runs locally immediately (persisted in `gil-local.json` with no silent backfill to any account). Once `gil:write` is approved, new balance snapshots and categorized ledger events queue in an account-partitioned durable outbox (`accounts/<account>/gil-outbox.json`), auto-enrolling logged-in characters with independent per-character `gil_enabled` / `gil_epoch` consent fencing and delete-history controls. The game reads the ledger back with `POST /api/v1/plugin/gil/ledger` (`gil:read`); filters travel in the body, not the URL. Synced gil balances, rollups, and transactions are strictly private to the signed-in account, never exposed publicly or in groups, and cascade on account deletion. Raw intraday snapshots and ledger rows retain for 1 year while daily balance and category rollups persist indefinitely.

Game APIs authenticate bearer proof independently from browser cookies. Version/protocol headers are compatibility labels, not authorization. Missing/unsupported versions receive HTTP 426; capabilities, public release downloads and credential revocation remain available. See [release metadata and gates](../ultros/src/web/plugin/releases.rs).

Mutations revalidate grant authority inside their database transaction. Account/grant locks order revocation against writes; list writes also lock their actual permission evidence and use the same CRDT merge path as other clients. Permission denial cannot be bypassed with a relational list-row write.

Observed characters are unverified game observations, not proof of Lodestone ownership. Private retainer uploads are owner-bound, consent/epoch checked, bounded and receipt-idempotent. They never write `active_listing`; only Universalis supplies public listings. Removing private snapshots or revoking consent must not make those observations public.

The scoped retainer-price lookup rechecks the registered private roster and normal website ownership in its transaction. It returns at most twenty captured/cached rows and same-world, same-quality comparisons excluding the account's own retainers. It does not mutate public market data or control the game. Missing registration is a resource conflict rather than an authentication failure. Private lookup results are memory-only and bound to the connected account/device; suggestions require a market review within thirty minutes and expire in the UI too.

## Notifications and revocation

The implemented game transport is bearer-authenticated HTTPS/SSE plus durable HTTP fetch/ack/read. **Game bearer tokens are not accepted by the browser market WebSocket.**

SSE carries only wake-ups, not event text or credentials. It rechecks the grant before each wake-up and on its sixty-second timer; connections also end after two minutes and reconnect. Scoped HTTP fetch checks current authority independently. A sixty-second polling fallback recovers missed or cross-instance wake-ups. A revoked idle stream may remain open until its next check, but it cannot authorize a new protected fetch.

Browser client-management controls revoke one/all clients. Revocation disables the game destination and cancels pending deliveries; explicit disconnect attempts server revocation and clears local credentials. Previously delivered data cannot be retracted. Ordinary website logout and changing FFXIV characters do not revoke an independently approved installation; account deletion invalidates its authority. A new pairing may name the installation it replaces (`previous_device`). If that device belonged to the approving account, its notification destination moves to the new one with its alert rules, and the old grant is revoked; otherwise the name is ignored.

Local CRDT checkpoints remain bound to their original account/origin. Network/session failures preserve unsent work; explicit resource permission denial removes that resource's cached checkpoints. Recovery preserves both copies and pauses edits when persistence or reconciliation needs attention.

## Validation and remaining limits

[Database integration tests](../ultros-db/src/plugin/tests.rs) cover pairing/consent, rotation/replay, scoped resources, private data, revocation and list permission behavior against isolated Postgres. Browser tests cover direct-link cleanup, HttpOnly continuation through sign-in, phone fallback, consent/denial, replay and account isolation. [Managed integration checks](../plugins/dalamud/Ultros.Lists.Smoke/HttpChecks.cs) exercise real browser approval, protected HTTP, concurrent CRDT checkpoints, SSE reconnect/recovery and disconnect. Release checks cover minimum versions and immutable downloads. Run the required root `check_ci.sh` plus the documented browser/managed checks before shipping relevant changes.

DPAPI does not isolate credentials from other plugins or malware in the same game process or OS account. A compromised client can use its approved authority; a compromised server is a different boundary from a leaked database digest. Scope limits, expiry, rotation and revocation reduce exposure without making the client a trusted enclave. See [portability and the possible WASM experiment](../plugins/dalamud/PORTABILITY.md) for the document-runtime boundary.

Windows validation does not establish Steam Deck/Proton or XIV on Mac compatibility. In-game behavior and those environments still need player testing.
