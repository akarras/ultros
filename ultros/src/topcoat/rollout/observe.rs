//! Buffered measurements for the private dashboard. Only fixed categories
//! are admitted. No body buffering, per-request SQL or high-cardinality labels.
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
    time::Duration,
};
use ultros_db::topcoat::{Counts, Delivery};

const MAX_DELIVERIES: usize = 4096;

type Labels = (&'static str, &'static str, &'static str);

#[derive(Default)]
struct Batch {
    counts: BTreeMap<Labels, Counts>,
    deliveries: Vec<Delivery>,
}

#[derive(Default, Clone)]
pub(super) struct Buffer(Arc<Mutex<Batch>>);

impl Buffer {
    pub fn record(
        &self,
        tool: &'static str,
        source: &'static str,
        outcome: &'static str,
        bytes: u64,
        elapsed: Duration,
    ) {
        self.add((tool, source, outcome), bytes, elapsed, None);
    }

    fn add(
        &self,
        (tool, source, outcome): Labels,
        bytes: u64,
        elapsed: Duration,
        exposure: Option<i64>,
    ) {
        let mut batch = self.0.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(id) = exposure {
            if batch.deliveries.len() < MAX_DELIVERIES {
                batch.deliveries.push(Delivery {
                    id,
                    outcome,
                    elapsed_us: elapsed.as_micros() as i64,
                });
            } else {
                metrics::counter!("ultros_topcoat_observations_lost_total").increment(1);
            }
        }
        let count = batch
            .counts
            .entry((tool, source, outcome))
            .or_insert_with(|| Counts {
                tool: tool.into(),
                source: source.into(),
                outcome: outcome.into(),
                ..Default::default()
            });
        count.events += 1;
        count.bytes += bytes as i64;
        count.elapsed_us += elapsed.as_micros() as i64;
    }

    pub fn drain(&self) -> (Vec<Counts>, Vec<Delivery>) {
        let batch = std::mem::take(&mut *self.0.lock().unwrap_or_else(|p| p.into_inner()));
        (batch.counts.into_values().collect(), batch.deliveries)
    }

    /// Put back first deliveries whose write failed, ahead of any recorded
    /// since, for the next flush to retry.
    pub fn restore(&self, mut deliveries: Vec<Delivery>) {
        let mut batch = self.0.lock().unwrap_or_else(|p| p.into_inner());
        deliveries.append(&mut batch.deliveries);
        let excess = deliveries.len().saturating_sub(MAX_DELIVERIES);
        if excess > 0 {
            metrics::counter!("ultros_topcoat_observations_lost_total").increment(excess as u64);
            deliveries.truncate(MAX_DELIVERIES);
        }
        batch.deliveries = deliveries;
    }
}

#[derive(Clone)]
pub(crate) struct Observation {
    pub(super) buffer: Buffer,
    pub(super) tool: &'static str,
    pub(super) source: &'static str,
    pub(super) outcome: &'static str,
    pub(super) exposure: Option<i64>,
}

impl Observation {
    pub(crate) fn finish(&self, body: &'static str, bytes: u64, elapsed: Duration) {
        let outcome = if body == "complete" {
            self.outcome
        } else {
            body
        };
        self.buffer.add(
            (self.tool, self.source, outcome),
            bytes,
            elapsed,
            self.exposure,
        );
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Choice {
    Join,
    Leave,
}
