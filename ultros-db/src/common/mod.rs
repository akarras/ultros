pub mod partial_diff_iterator;
#[cfg(test)]
pub(crate) mod test_db;

/// Run the rest of the transaction without parallel workers.
///
/// PostgreSQL shares memory with its workers through `/dev/shm`, and a connection
/// that has used workers once keeps about 1.2 MB there until it closes. Docker
/// allows 64 MB by default, so about fifty pooled connections fill it, and then
/// any statement that needs shared memory fails with "could not resize shared
/// memory segment ... No space left on device". Use this for statements that run
/// often on pooled connections.
pub(crate) const NO_PARALLEL_WORKERS: &str = "SET LOCAL max_parallel_workers_per_gather = 0";
