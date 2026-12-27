# Vendored `reactive_graph` 0.2.16 — Ultros patch

This directory is an unmodified copy of the `reactive_graph` 0.2.16 crate
from crates.io (the newest 0.2.x, which `leptos` 0.8.22 accepts) **plus** the change
described below. It is wired in through `[patch.crates-io]` in the root
`Cargo.toml`, so every crate in the workspace that depends on `reactive_graph`
0.2.x transparently gets this copy.

`ULTROS_PATCH.diff` is the complete diff against the pristine crate, in the
shape it would be submitted upstream. Everything outside that diff (and this
file, `rustfmt.toml`, the `[workspace]` table in `Cargo.toml`, and the
`memo_concurrent` `[[test]]` entry) is byte-for-byte upstream.

## What it fixes

`MemoInner::update_if_necessary` `take()`s a memo's cached value out of its
`RwLock` while the memo's closure runs and only stores the new value
afterwards. Nothing serializes that window across threads, and the memo's
`state` is only stamped `Clean` *after* the closure. So on a multi-threaded
runtime two things go wrong:

1. **`called Option::unwrap() on a None value` at `arc_memo.rs:334`.**
   Thread A reads the memo, sees it `Clean`, and heads for the value. In
   between, a source changes and thread B starts recomputing — it `take()`s
   the value. Thread A now finds `None` and `unwrap()`s it. (A second shape:
   both threads see `Dirty`, both `take()`, and the loser's closure is seeded
   with `None` as its previous value.)
2. **Lost updates.** A source that changes while the closure is running marks
   the memo `Dirty`; the closure then finishes and overwrites that with
   `Clean`, so the memo serves the stale value until the *next* change.
3. **A signal read that coincides with a write on another thread panics as
   "already been disposed".** `ArcRwSignal::try_read_untracked` (and every
   other reader built on `Plain::try_new`) is a plain `RwLock::try_read`, so
   it fails whenever another thread holds -- or is queued for -- the write
   lock. `set` holds it only for the assignment, but that is enough for a
   `get` to land on, and a writing thread that gets preempted keeps the lock
   for a scheduler quantum. `get` then treats the `None` as a disposed
   signal. This is what actually made `memo_concurrent`'s stress test flake
   on CI after the first two fixes landed (akarras/ultros#1491): the memo's
   closure read its source signal at the moment the writer thread was
   setting it. It is not specific to memos -- any cross-thread
   `signal.get()` racing a `set()` can hit it.

On the Ultros server this is not theoretical. Leptos' `<Suspense>` SSR path
spawns an isomorphic effect onto the tokio pool (`Effect::new_isomorphic` →
`reactive_graph::spawn` → `tokio::spawn`). When the resource a boundary is
waiting on resolves, that effect `dry_resolve`s the boundary's children on a
worker thread at the same moment the response stream re-renders them on the
connection's thread — and both read the memos the resource just dirtied
(`filtered_listings`, `sale_probe_state`, … on the item page). Production saw
~1,000 of these panics per day (`docker logs ultros`), surfacing as:

- GlitchTip "SSR render task failed" (`ssr_drain.rs:152`, `task … panicked
  with message "called Option::unwrap() on a None value"`) when the panic
  lands on the render task, and
- ~900/day `abandoned SSR response still rendering past the drain cap`
  warnings when it lands on the effect task instead: the effect dies without
  signalling the boundary, the stream never completes, the visitor gives up,
  and `DrainOnDrop` times out 60 s later.

## What the patch does

- Adds a per-memo `ComputeLock` (mutex + condvar recording the computing
  thread) so recomputation is serialized: a thread that finds the memo
  needing an update while another thread is already computing it waits, then
  re-checks and skips the redundant run.
- Marks the memo `Clean` *before* running the closure (under the compute
  lock) and never overwrites a `Dirty` that arrived meanwhile, so no update
  is lost. The non-recompute path likewise only settles `Check` → `Clean`.
- Restores `Dirty` if the closure unwinds, allowing a later read to retry
  instead of leaving an empty cache marked `Clean`.
- `ArcMemo::try_read_untracked` no longer `unwrap()`s: if it finds the value
  taken out, it waits for the computing thread and retries under the same
  read lock it hands out. A read from *inside the memo's own closure*
  (reentrancy — never supported; it used to recurse until the stack
  overflowed) now returns `None` from `try_*` / the usual "disposed" panic
  from `get()`.
- `Plain::try_new` (the read guard behind `ArcRwSignal`, `ArcReadSignal`,
  `ArcStoredValue` and the memo's cached value) waits for a writer instead
  of failing at once: it retries `try_read`, yielding and then sleeping
  between attempts, for up to one second before returning `None`. The wait
  is bounded rather than a blocking `read()` because the writer may be
  *this* thread (a signal read from inside its own `update` closure), which
  would deadlock; that case still fails as before, just later. On wasm32
  there are no other threads, so it returns `None` immediately as before.

`tests/memo_concurrent.rs` reproduces the memo race (it fails on pristine
0.2.15 with tens of thousands of panics in two seconds and a stale final
value), pins the reentrancy behaviour and recovery after a panicking
computation, and reproduces the signal read/write race (four readers against
a tight `set` loop fail every run without the `Plain::try_new` change).

The follow-up in #1494 fixes a second race in the original retry logic: a
writer can publish and release compute between a cache miss and the reader's
ownership checks. Two such misses exhausted the one-retry limit and reported
an undisposed memo as disposed. The slow read path now claims compute and
checks the cache again before releasing it. A later panicking computation is
retried after releasing both locks; contention has no arbitrary retry limit.
The uncontended cached read still takes only its existing value read lock.

The follow-up for akarras/ultros#1511 fixes a regression the patch itself
introduced. After taking the compute lock, `update_if_necessary` called
`needs_update` a second time to skip a recompute another thread had just
finished. `needs_update` in the `Check` state walks the sources and calls
`update_if_necessary` on each, and that walk is not idempotent: on an
`ArcAsyncDerived` it *consumes* the dirty flag (returning `true` and stamping
`Clean`). A memo that reads a resource — the grid's `rows` memo on the Trends
page — walked the resource once, which recomputed the resource's source memo
and marked the resource dirty, then walked it again and cleared that flag; the
resource's own task woke to a clean node over a clean source and never reran
its future, so changing the window (or world) on Trends refetched nothing.
The re-check is now a state check: `Clean` means the recompute we waited for
has landed, anything else still runs the closure. `tests/async_source_walk.rs`
reproduces the page's graph (label, view and grid readers, fresh and hydrated)
and fails on the previous version of the patch in every shape that has a memo
reader over the async value.

The follow-up in akarras/ultros#1812 fixes a lost update in the path that does
*not* recompute. A memo in the `Check` state walks its sources and, when none
of them changed value, settles to `Clean`. A source that changed on another
thread during that walk had already stamped `Check` again, and settling
overwrote it, so the memo served its old value until the next change. The walk
can be long, because it recomputes the sources. On the currency page `rows`
needs two resources: the first to answer recomputed it to the same empty list,
the second answered meanwhile, and the server streamed an empty grid that the
browser could not hydrate. `MemoInnerReactivity::marks` now counts incoming
marks, and a walk settles only when none arrived since it began.
`a_change_during_an_unchanged_walk_is_not_lost` in `tests/memo_concurrent.rs`
forces that order with channels and fails without the counter.

The unit tests in `src/computed/arc_memo.rs` use thread-local, test-only
scheduling hooks and channels to force the publish-before-owner-check
interleaving (fails before the repair) and a computation unwind in the same
window. The stress tests retain caught panic messages and no longer replace
the process-wide panic hook, so a future failure preserves its cause.

## Effect bodies vs. a forced teardown (akarras/ultros#1520 follow-up)

`Effect::new`, `new_isomorphic`, `watch` and `watch_sync` run their bodies on
spawned tasks. On the multi-threaded server runtime a body can be mid-run on
one worker while another thread tears the tree's root down —
`leptos_integration_utils::from_app` calls `owner.unset_with_forced_cleanup()`
as the last item of every response stream, and an abandoned render drops the
root outright. Every arena read the body makes after that point panics with
"you tried to access a reactive value … but it has already been disposed",
although the body was started while the tree was alive. On Ultros that was
the tail left after #1520 (which fixed the *arena* mix-up): GlitchTip #7388
(`cookies.rs:174`, the home-world cookie memo read by a `<Suspense>` effect's
`dry_resolve` walk) and the `leptos_i18n context.rs:213` locale effect in
#7382, a handful per day, clustered under load when the effect task lags the
render. A cleanup that lands before the task is polled is already safe — the
effect's `Receiver` holds a `Weak`, so the task ends silently. One that lands
after the task has taken its wake-up but before its body starts is not: see
"closing the tracker" below.

`src/owner/activity.rs` adds a per-tree in-flight counter (`Activity`,
shared by every owner in a tree the same way the arena is). The four effect
constructors run each body under `Owner::run_effect_body` /
`effect_body_guard`, and the root's `unset_with_forced_cleanup` and its
`Drop` wait (bounded, 5 s) for the count to reach zero first. A thread that is
itself inside one of the tree's bodies never waits (thread-local
`ENTERED`), so a body that tears down its own tree cannot deadlock, and on
wasm — single-threaded, so `running > 0` always means the current thread —
the wait is never entered. `tests/effect_disposed_first_run.rs` reproduces
the race on a multi-thread runtime through both teardown paths (fails on the
previous version of the patch with the exact production message) and pins the
pre-poll orderings and the self-teardown case.

**Closing the tracker (2026-09-23).** Waiting alone left a window, and #7382
kept firing (~1/day, always during DB-pool stalls) after it shipped. An effect
task that has passed `rx.next()` but not yet taken its guard is not counted.
The teardown then sees `running == 0`, clears the arena, and the body starts
against dead signals. So a *root* teardown (`unset_with_forced_cleanup` on an
owner with no parent, or the root's `Drop`) now also sets `closed` on the
tracker, under the same mutex `enter` takes. A body either entered before the
close, and is waited for, or `enter` returns `None`. Then
`run_effect_body` / `effect_body_guard` return `None` and the effect task
breaks out of its loop without running. A non-root forced cleanup only waits,
because its tracker is shared with sibling subtrees that live on.
`an_effect_body_never_starts_after_its_tree_is_torn_down` races 20,000
effect first-polls against teardowns on a 4-worker runtime. Before the fix,
about 2,500 of them ran their body against a disposed signal. After it, none
do.

## Sandboxed arena scopes restore the previous arena (2026-11-01)

Prod heap profiles after jemalloc profiling shipped
(akarras/ultros#1711) showed the process growing ~0.5 GB/h: live heap
dominated by `ArenaItem` values created during SSR item-page renders
(memos/signals under `Recipe`/item views), retained for hours although
renders last ~70 ms at ~30 concurrent. The sandboxed thread-locals are
the seam: `Sandboxed` polls set the *arena* but not the *owner*, and
`Owner::with` restored the owner but not the arena, so outside those
scopes (integration glue between polls of a streaming response on a
shared worker thread, post-`await` view walks) the arena and the owner
could belong to different requests. A value created in that gap is
inserted into one request's arena while registered for cleanup against
another's, whose cleanup removes from its own arena and can never find
it — the node leaks for the life of that arena.

The patch makes both scoped setters symmetric: `Owner::with` and
`Sandboxed` polls now save the previously-active arena
(`Arena::replace`) and restore it when the scope ends
(`Arena::restore`), so after any scoped section the thread is back to
the outer scope's arena/owner pair instead of whichever request ran
last. It also adds cheap bookkeeping counters
(`owner::arena_diagnostics()`: inserts, unregistered inserts, cleanup
removes/misses, explicit removes — surfaced as
`ultros_reactive_arena_*` gauges) and `Owner::arena_len()` so tests and
prod can assert a completed render leaves its request arena empty.
Regression coverage lives in `ultros/src/ssr_drain.rs` (probe pages and
the real item page, sequential/concurrent/abandoned; every render must
end with `arena_len() == 0` and every drop-counted value dropped).
Note: the leak was not reproduced locally end-to-end — the tests pin
the invariant, and the prod gauges/dumps are the arbiter after deploy.

One upstream subtlety preserved while instrumenting: `ArenaItem::dispose`
must drop the removed value *after* the arena lock is released (as
upstream's one-liner does); dropping it inside `with_mut` re-enters the
arena from memo/signal drops and hangs upstream's `cleanup` tests.

## SSR request arena retention (2026-11-02)

The post-deploy heap profile still attributed about 7 GiB to request arena
SlotMap buffers, despite balanced node insertion/removal counters. Node cleanup
alone does not prove that the arena allocation has been released.

`ArcAsyncDerived::try_read_untracked` spawns a readiness waiter for suspense.
SSR `LocalResource` uses a mock derived resource that deliberately stays pending.
The waiter's future owns its waker list, which stores the waiter's own task
waker; its `Sandboxed` wrapper retains the request arena. Dropping the resource
and removing every arena node therefore does not end that task.

Register an abort handle with the reading owner's cleanup and run the waiter
through `Abortable`. This releases its suspense handle and arena even when the
resource never becomes ready. It does not cancel the resource's fetcher.

`effect_disposed_first_run` now checks 32 pending mock-resource teardown cycles,
normal readiness completion, and completed resource/effect cleanup using
`Owner::arena_weak_reference()`. Run these tests with
`--features effects,hydration,sandboxed-arenas`; `scripts/check_tests.sh` includes that gate.
The concurrent real item-page test also checks arena allocation release.
Cleanup callbacks also save and restore the previous arena, just like
`Owner::with` and `Sandboxed` polls. Previously they left the cleaned owner's
arena active: the next spawned task could capture that arena even under a
different owner. A dedicated lifetime test covers that capture path.

Tracing the remaining intermittent item-page retention found owners with zero
nodes or running sandboxed futures, retaining only `SuspenseContext` and
`LocalResourceNotifier` contexts. The notifier's pending channel can keep a
render waker alive, which in turn holds the scoped owner: waiting for the
owner to drop its contexts leaves a cycle. `LocalResourceNotifier::from` now
registers a cleanup that closes the channel. It captures the notifier storage
weakly and drops the sender outside its mutex. A regression test models the
render waker holding its owner; it fails against the original notifier and
passes with the cleanup hook.

Late hydration serializers create another cycle: the shared context buffers
a future holding a resource's child owner, and that owner holds the same
shared context. The hydration-data stream can finish before a later render
walk registers that serializer. Removing all arena nodes does not release
the buffered future's owner or its arena.

Root teardown now calls `SharedContext::close()` after effect quiescence and
owner cleanup; root destruction does so through a weak context link as well,
covering abandoned renders. The companion `vendor/hydration_context` patch
empties the actual pending-work buffers and rejects late registrations. Merely
dropping an owner/context link is insufficient because stream wakers can retain
the same buffers independently. Futures drop outside the buffer locks to permit
reentrant cleanup. Ordinary effect cleanup and forced child cleanup leave the
live context open, and surviving owner clones retain their context access.
Tests cover both root teardown paths while a stream still holds the buffers.

Sandboxed future and stream polls now capture the owner weakly as well as the
arena, and restore both using an unwind-safe guard. Previously a poll could
render under one arena while the worker's owner belonged to another request.
`OwnedView` registers a parent cleanup after rendering; that mismatch could
attach its owner-retaining callback to a different, already-cleaned request.
`StickyArena` now scopes its entire handler poll with `Sandboxed::with`, rather
than relying on a pending poll to leave thread-local state activated.

Cleanup registered after an owner tree is closed executes immediately, outside
the owner lock. Otherwise an owner-retaining cleanup added after the final pass
could form a permanent cycle. Regressions cover the captured owner/arena pair,
restoration after panic, and cleanup registration on a closed tree.

Production heap growth must still be checked after deployment; the local
reproduction proves the retention mechanism, not that it accounts for every byte.

## Tracked reads vs. a concurrent disposal (2026-12-01)

`Track::track` checked `is_disposed()` and then called `to_any_source()`,
which looks the signal up in the arena a second time and panics if it is gone.
A root teardown on another thread can land between the two lookups, so a
*tracked* `try_get` / `try_with` — whose contract is to return `None` for a
disposed signal — panicked with "you tried to access a reactive value … but
it has already been disposed". Production hit it from the cookie slice memo
(`ultros-frontend-core/src/global_state/cookies.rs:184`, already a `try_with`
after #7388) during a memo recompute on a tokio worker: GlitchTip #7387, panic
location `src/signal/subscriber_traits.rs:112:29`.

`ToAnySource` gains `try_to_any_source()` (default: the old check-then-convert,
so the other implementors are unchanged), and the `AsSubscriberSet` blanket
impl overrides it with a single arena lookup. `track` uses it and returns
without subscribing if the signal is gone; the following `try_read_untracked`
then yields `None`. `to_any_source()` itself still panics, as upstream, for
callers that hold a signal they expect to be alive.
`tests/track_disposed_race.rs` spins tracked `try_get`s inside a memo while
the owning root is cleaned up on the main thread; before the fix about 70 of
2,000 rounds panicked at exactly the production location, after it none do.

## Upstream status

Not yet reported upstream as of 2026-10-19; the newest published
`reactive_graph` (0.3.0-rc0) still has the same `take()` /
unconditional-`Clean` memo code (`computed/inner.rs:128`, no compute lock) and
the same `try_read`-only `Plain::try_new`. Once it is fixed upstream and
`leptos` picks up the new version, delete this directory and the
`[patch.crates-io]` entry.

### Rebase log

- **0.2.15 → 0.2.16 (2026-10-19).** Upstream's only source change is in
  `src/owner.rs`: `cleanup`/`unset_with_forced_cleanup` now collect the values
  `Arena::remove` returns into a `nodes_to_drop` vec and let it drop *after*
  the arena lock is released, so a `Drop` impl (or an `on_cleanup`) that
  touches the arena no longer re-enters the lock and deadlocks. It also adds a
  `#[cfg(test)] mod tests` to `owner.rs` covering those orderings. Both merged
  with this patch's `owner.rs` hunks (the `Activity` tracker lives in
  different functions) with no conflicts.

## Maintaining

- Bumping `leptos` to a version that pulls a newer `reactive_graph` will make
  cargo warn that the patch is unused (`[patch]` only applies to the exact
  semver range it satisfies) — re-vendor the new version and re-apply
  `ULTROS_PATCH.diff`.
- Format with the crate's own `rustfmt.toml` (`cargo fmt` inside this
  directory); the root `cargo fmt --all` does not touch it.
- `ULTROS_PATCH.diff` was regenerated 2026-11-02 against the
  pristine crates.io `.crate` for 0.2.16 (byte-identical `src/` to the
  monorepo tag outside this patch's files, verified by diffing the two
  trees); regenerate it the same way after any vendored edit so the
  patch stays re-appliable. The 2026-12-01 regeneration had no `.crate`
  at hand: it reconstructed the pristine tree by reverse-applying the
  previous diff (`git apply -R`), diffed per file in git path order, and
  checked that the new diff applied to that tree reproduces this one.
  The 2026-12-27 regeneration was made the same way.
- Run its tests with
  `cargo test --manifest-path vendor/reactive_graph/Cargo.toml --features effects`;
  `scripts/check_tests.sh` runs the unit tests and the `memo_concurrent`,
  `async_source_walk` and `effect_disposed_first_run` regression tests in CI. `--features effects` matters:
  without it `Effect::new` is a no-op, so `async_source_walk`'s readers never
  run and every shape passes against the broken code too.
