# Topcoat release controls

**Current state — Labs volunteers only.** Nobody is assigned automatically, including to an A/A test. Updating this code, applying migrations, opening the operator console or editing its preview does not start a release. [Known gaps](topcoat-validation.md) are still open. There is no scheduled promotion.

## Use the console before parity

1. Keep the [existing Labs switch](topcoat-beta.md#running-a-preview) in `cookie` mode on both web replicas. Unset or `off` always forces Classic. The legacy default-on aliases now mean `cookie` even after parity approval. A single exact `TOPCOAT=1` opts in. A zero, malformed value or multiple preferences select Classic.
2. Apply the normal expand-only [migration](../../migration/src/m20261216_000001_topcoat_rollout.rs) on the migration owner before updating web replicas. It creates an empty control document, hourly counts and first-visit results. No player or market tables change. Keep `ULTROS_SKIP_MIGRATIONS=1` on web replicas that share this owner, including during binary rollback. Earlier binaries cannot run migrations against a newer schema.
3. The console is optional. To enable aggregate measurements, give both web replicas a separate random `ULTROS_TOPCOAT_OPERATOR_TOKEN` through the deployment secret store. Use 32–256 visible ASCII characters, for example 32 random bytes encoded as hex. Do not reuse the market token or cookie key. Omission disables both the console and the collector. The existing server metrics still work. The worker never mounts the console.
4. Keep the **entire metrics listener private**. The usual port is 9091. Bind any Docker host mapping to loopback and use an SSH tunnel or a trusted TLS endpoint. Do not forward the metrics port through the site proxy. Open `/topcoat` on that private port. The static shell has no data. The API requires the bearer token and never accepts it in the URL. The tab keeps the token in memory only. Use **Lock** when finished.
5. Verify that both replicas report **Automatic enrollment locked**, Labs opt-in and zero active studies. Select any tool to preview percentages. An A/B preview at 10% shows 5% Topcoat, 5% Classic control and 90% outside the test. Nothing is saved. The server also rejects start and resize commands while locked.
6. Verify that both replicas are being scraped, metrics persist through a process restart and alerts reach the operator before considering general availability. Check the actual listing and sale endpoints as well as the health route. [Run the renderer probe on each origin](topcoat-beta.md#release-sequence). In this build both `cookie` and legacy `1` expect Classic when no preference is present.

## Reading the dashboard

| Signal | Unit and limits |
| --- | --- |
| Browser activity | Completed top-level HTML navigations from recognized browser families during the current UTC hour and previous 23 hours. Repeated requests count. This is not an audience estimate. Crawlers can impersonate a browser. |
| Qualifying page loads | In the A/B sample planner, the subset of Classic requests meeting the first-visit criteria when there is no active study for this tool. Included in Classic totals. No identifier is created. This bounds potential participants in the observed traffic, including repeat visits, failed loads and partial hours. An A/A study after approval can measure actual assignments. |
| Labs changes | Accepted join and leave actions, excluding repeated choices. These are actions and cannot be used as unique adoption or retention rates. |
| Origin delivery | Time until the server finishes the uncompressed HTML body, including backpressure. Averages exclude failures, interrupted responses and fallbacks. The HTML size omits JS, WASM, images and compression. |
| Fallbacks | Deliberate Full tools requests, locale fallbacks and other automatic fallbacks are distinct. Other fallbacks include unsupported combinations and unsuccessful reads. A redirect is recorded separately. A redirect, an HTTP error, a body error or an interrupted response counts as a failed first delivery. |
| First visit | Only for future A/A and A/B groups. The first eligible document records one assignment before rendering. Subsequent visits never increment this denominator. A fallback stays in its original group. Missing delivery data includes in-flight responses and deliveries lost when a replica exits before it can write them. |
| Visible result | Item studies only. The same short observer in both document heads checks for at least half of a populated price or verified empty-result element in the viewport while the tab is visible. It stops at ten seconds, on page hide or after the first report. A skeleton or failed lookup does not count. |

The aggregate buffer has fixed labels, flushes approximately every 15 seconds into the shared Postgres database and never buffers HTML bodies. Refresh the console for new totals. A flush waits up to 30 seconds for a slow database. If it still fails, the batch’s totals may be lost because an increment cannot be repeated safely, but its first-visit deliveries are kept in memory and retried. The private Prometheus listener exposes `ultros_topcoat_observations_lost_total`, `ultros_topcoat_assignment_rejected_total` and, when the gate opens, `ultros_topcoat_policy_available`. Check the [existing origin histograms](topcoat-beta.md#comparing-the-two-renderers-during-the-pilot) for tails. Never compare the current self-selected Labs group to Classic as a randomized result.

## What must pass before unlocking

Keep [the code lock](../../ultros/src/topcoat/rollout/policy.rs) at `None` through **full** parity review. The route count alone is insufficient. Review every workflow in the [route inventory](topcoat-routes.md), including the limitations shown in both Labs panels. Record the reviewed build, fixtures, browser matrix and remaining defects.

- Verify every supported language, saved settings, themes, search, bookmarks, Back, full-runtime escape, keyboard access and narrow phones.
- Replay identical price, tax, inventory and sales snapshots for item views and every analyzer. Check advanced filters, legacy combinations, saved views, exports and missing-market cases.
- Verify device and account lists, shared edits, locked trips, revoked access, offline conflicts and recovery on two devices. Include sign-in, settings, retainers, alerts, groups and isolated plug-in flows.
- Verify real ad delivery, opt-out, cold and warm navigation on real devices, monitoring retention, error alerts and a rollback rehearsal across both web replicas.
- Review the first-party study cookie, consent handling, retention and player-facing privacy disclosures for the intended audience before enabling assignments. GPC and DNT requests are excluded. No study cookie, timing script or reporting endpoint is enabled by this build.

After full sign-off, a **separate reviewed change** must replace the lock with a unique approval identifier and update its lock regression test. Keep the host in `cookie` mode. Old rules with another approval identifier cannot run. Start each study explicitly from the private console. Never change the shared cookie key during a study.

## Future manual operation

Each tool has its own flag. The allowlist includes item pages, Item Explorer, home, supported list and retainer views, and nine independent analyzers. Joining a study requires a supported English document navigation with no query parameters except language. Explicit preferences, prefetches, recognized bots, plug-in pages, invitations, account screens, private endpoints and fragments cannot enroll. Existing assignments can follow filters and same-tool refreshes. A user's **Leave beta** or **Return to classic** always wins.

| Method | Assignment |
| --- | --- |
| A/A | Split the enrolled browsers equally and render Classic for both groups. Verify counting, report coverage, stable assignments across replicas and the baseline before choosing a sample target. |
| Percentage rollout | One stable random bucket per browser and tool. Start with a small safety canary if approved. A manual increase keeps the original group. A decrease removes higher buckets. There is no control-group claim. |
| A/B | Split enrolled browsers equally between Classic and Topcoat. Choose scope, coverage, duration, baseline and minimum worthwhile improvement in advance. A fixed study cannot change those inputs. Stop it and start a fresh study to change the design. |

The tool-specific, encrypted, host-only cookie is Secure, HttpOnly and SameSite Lax. It expires with the study, at most 28 days. All eligible browsers in that tool receive a random bucket, including those outside coverage. Regular accounts, analytics IDs, IP addresses, worlds and search terms are not randomization keys. The database stores a study-scoped digest for enrolled A/A and A/B browsers only. A report supplies only a result category and elapsed milliseconds. The first valid report within two minutes wins. An hourly task prunes records older than 35 days while the collector runs. If retiring the collector, arrange a final purge after retention. Cookie deletion, blocked cookies, simultaneous first tabs and multiple devices can change browser counts.

The primary outcome on item pages is a visible price or verified empty result within two seconds. On the other tools it is successful origin delivery without a fallback. Neither measure establishes that the user completed a task. The denominator includes all recorded assignments in each arm. Missing reports, hidden visits and timeouts remain visible.

A/A and A/B enrollment closes two minutes before the study expires so the last browser can report. A first assignment has a 100 ms database deadline. On failure the response stays in Classic and carries no new study cookie. A timed-out write might still commit. The console counts records with neither a server delivery nor a browser report as unconfirmed and withholds the final interval while any remain. Refresh after the next flush and investigate persistent gaps before relying on the counts.

The planner uses a [two-proportion approximation](https://www.statsmodels.org/stable/generated/statsmodels.stats.proportion.samplesize_proportions_2indep_onetail.html) with two-sided 5% significance and 80% power. Replace the illustrative defaults with a measured Classic baseline and the smallest improvement that would matter. The plan stores both inputs in tenths of a percentage point. The final descriptive 95% [Newcombe interval](https://www.statsmodels.org/stable/generated/statsmodels.stats.proportion.confint_proportions_2indep.html) is for one fixed comparison.

Stop for harm at any time. Wait for the planned end and verify the predeclared sample, report quality and [assignment ratio](https://www.microsoft.com/en-us/research/articles/diagnosing-sample-ratio-mismatch-in-a-b-testing/). The console warns on a 50/50 chi-square statistic above 10.828 with at least 20 assignments, or report coverage differing by over five percentage points. These are diagnostics. An A/B comparison gets no final interval if it stopped early, either group missed its sample target, the retention window is incomplete, an arm has no measurements or either diagnostic fires. The console never declares a winner or promotes a release.

### Stop and verify

Use **Stop study** or **Stop all studies** to return automated assignments to Classic. These preserve explicit volunteers. Changes use the shared revision to reject stale tabs. A successful update reloads this replica. Other replicas poll every two seconds and reject a failed read or a cached plan older than six seconds. Existing open tabs keep their document until navigation. Confirm both replicas show the new revision and verify an affected browser on the next full load. For a host-wide rollback that also disables explicit Labs opt-ins, use [the existing off procedure](topcoat-beta.md#release-sequence).

During a rolling update, a plan marked **Inactive here** can still be serving on the other replica. You can stop that plan from a locked console. The next release must retire any unexpired plan before creating a replacement for the same tool.

## Local validation

```sh
cargo test --locked -p ultros --bin ultros topcoat::rollout
node --test integration/topcoat-measurement.test.cjs
npm --prefix integration run test:topcoat-console
```

The browser fixture intercepts every request and never submits an edit to a real console. For the two-replica database rehearsal set `ULTROS_TOPCOAT_TEST_DATABASE_URL` to a disposable `postgres://` database on `127.0.0.1` with an explicit port and a database name beginning with `ultros_topcoat_`. The test uses a new schema and an approval available only inside the test process.

```sh
cargo test --locked -p ultros --bin ultros replica_controls_assignment_reporting_and_rollback -- --ignored
```

To verify the locked state on a fresh [local preview](topcoat-beta.md#running-a-preview), use a throwaway `ULTROS_TOPCOAT_OPERATOR_TOKEN` in both the local server and test environment. Supply the actual web and metrics loopback ports. This check opens the private dashboard, makes three public page requests and waits for their aggregate counts. It refuses redirects and makes no changes to the plan.

```sh
node integration/topcoat-locked.cjs http://127.0.0.1:31882 http://127.0.0.1:9091
```
