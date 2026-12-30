//! Reads of millions of rows that let the rest of the process run.
use futures::{Stream, StreamExt};

/// Hand out `rows` and pause now and then, even when the next one is ready.
///
/// sqlx reads its socket without using up tokio's cooperative budget. If
/// PostgreSQL sends faster than the caller works, the caller's loop never waits
/// for anything. The thread running it may be the one that watches the network
/// for all others, so the whole process stops answering until the last row: 30
/// to 60 seconds for the 16 million recent sales that the analyzer loads.
pub(crate) fn yielding<S: Stream>(rows: S) -> impl Stream<Item = S::Item> + Unpin {
    Box::pin(rows.then(|row| async {
        tokio::task::consume_budget().await;
        row
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
    };

    #[tokio::test]
    async fn rows_that_are_always_ready_do_not_stop_everything_else() {
        let turns = Arc::new(AtomicU32::new(0));
        let counter = turns.clone();
        let other = tokio::spawn(async move {
            loop {
                counter.fetch_add(1, Ordering::Relaxed);
                tokio::task::yield_now().await;
            }
        });
        let rows: Vec<_> = yielding(futures::stream::iter(0..10_000)).collect().await;
        assert!(rows.into_iter().eq(0..10_000));
        assert!(turns.load(Ordering::Relaxed) >= 50);
        other.abort();
    }
}
