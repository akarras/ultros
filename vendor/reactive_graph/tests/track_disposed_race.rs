//! A tracked read that races the signal's disposal on another thread.
//!
//! `Track::track` checked `is_disposed()` and then looked the signal up a
//! second time in `to_any_source()`. On the multi-threaded SSR runtime the
//! request root can be torn down between those two arena lookups, and the
//! second one then panics with "you tried to access a reactive value … but it
//! has already been disposed" even from `try_get` / `try_with`, whose whole
//! point is to return `None` for a disposed signal (GlitchTip #7387, latest
//! shape: `cookies.rs:184:44`, the cookie slice memo's `try_with`, reached
//! from a memo recompute on a tokio worker).

use reactive_graph::{
    computed::ArcMemo,
    owner::Owner,
    signal::RwSignal,
    traits::{Get, GetUntracked},
};
use std::{
    panic::{catch_unwind, AssertUnwindSafe},
    sync::{Arc, Barrier},
    thread,
};

const ROUNDS: usize = 2_000;

#[test]
fn a_tracked_try_get_never_panics_when_the_signal_is_disposed_concurrently() {
    let start = Arc::new(Barrier::new(2));
    let mut panics = Vec::new();

    for _ in 0..ROUNDS {
        let owner = Owner::new();
        let signal = owner.with(|| RwSignal::new(1u32));

        let reader = {
            let start = Arc::clone(&start);
            thread::spawn(move || {
                // The memo's closure is the observer, so every `try_get` in it
                // goes through `track` → `to_any_source`.
                let memo = ArcMemo::new(move |_| {
                    let mut reads = 0u64;
                    while signal.try_get().is_some() {
                        reads += 1;
                    }
                    reads
                });
                start.wait();
                catch_unwind(AssertUnwindSafe(|| memo.get_untracked()))
            })
        };

        start.wait();
        owner.cleanup();

        if let Err(payload) = reader.join().expect("reader thread") {
            let message = payload
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| {
                    payload.downcast_ref::<&str>().map(|s| s.to_string())
                })
                .unwrap_or_default();
            panics.push(message);
        }
    }

    assert!(
        panics.is_empty(),
        "{} of {ROUNDS} tracked reads panicked; first: {}",
        panics.len(),
        panics.first().cloned().unwrap_or_default()
    );
}
