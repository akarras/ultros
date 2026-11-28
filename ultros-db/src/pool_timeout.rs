//! Recognising "the connection pool is saturated" among database errors.
//!
//! When Postgres falls behind (box-wide IO stalls, a burst of crawler traffic
//! fanning out across every world) requests queue in sqlx's acquire and the
//! ones at the back give up with `DbErr::ConnectionAcquire(Timeout)`. Nothing
//! about that request is wrong: the same URL succeeds a few seconds later.
//! Callers use these helpers to answer `503` and log at `warn!` instead of
//! filing every queued request as its own error-tracker event — one stall
//! used to file hundreds of "Error getting listings" / "Returning web error"
//! reports in a minute.

use sea_orm::error::{ConnAcquireErr, DbErr};

/// Whether `err` is a pool-acquire timeout.
pub fn db_err_is_pool_timeout(err: &DbErr) -> bool {
    matches!(err, DbErr::ConnectionAcquire(ConnAcquireErr::Timeout))
}

/// Whether any error in `err`'s chain is a pool-acquire timeout.
///
/// Walks the whole chain rather than only the outermost error so a
/// `.context(..)` added somewhere between the query and the handler doesn't
/// hide it.
pub fn is_pool_timeout(err: &anyhow::Error) -> bool {
    err.chain().any(|cause| {
        cause
            .downcast_ref::<DbErr>()
            .is_some_and(db_err_is_pool_timeout)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Context;

    fn pool_timeout() -> DbErr {
        DbErr::ConnectionAcquire(ConnAcquireErr::Timeout)
    }

    #[test]
    fn recognises_a_bare_pool_timeout() {
        assert!(db_err_is_pool_timeout(&pool_timeout()));
        assert!(is_pool_timeout(&anyhow::Error::from(pool_timeout())));
    }

    /// The production error text is exactly what `anyhow` renders for this
    /// shape: "Failed to acquire connection from pool: Connection pool timed
    /// out" with the `ConnAcquireErr` as its cause.
    #[test]
    fn matches_the_production_message() {
        let err = anyhow::Error::from(pool_timeout());
        assert_eq!(
            err.to_string(),
            "Failed to acquire connection from pool: Connection pool timed out"
        );
    }

    #[test]
    fn sees_through_added_context() {
        let err = Err::<(), _>(pool_timeout())
            .context("loading listings")
            .unwrap_err();
        assert!(is_pool_timeout(&err));
    }

    #[test]
    fn other_db_errors_are_not_pool_timeouts() {
        for err in [
            DbErr::ConnectionAcquire(ConnAcquireErr::ConnectionClosed),
            DbErr::RecordNotFound("1".into()),
            DbErr::Custom("boom".into()),
        ] {
            assert!(!db_err_is_pool_timeout(&err), "{err}");
            assert!(!is_pool_timeout(&anyhow::Error::from(err)));
        }
        assert!(!is_pool_timeout(&anyhow::anyhow!(
            "Connection pool timed out"
        )));
    }
}
