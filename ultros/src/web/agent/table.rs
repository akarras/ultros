//! Browser-only constraints. The row producer supplies a stable comparator
//! and the caller can attach typed predicates without sending every candidate
//! to the browser. A public API request has no additional predicates.
use super::analyzers::{ResultWindow, TableFilter, ranked_page};
use std::cmp::Ordering;
use ultros_grid_core::metrics::{MetricFilter, ValueExtractor, compare_values};

pub(crate) struct TableRequest<T> {
    pub window: ResultWindow,
    pub filters: TableFilter,
    pub grid: GridQuery<T>,
}

impl<T> TableRequest<T> {
    pub(super) fn api() -> Self {
        Self {
            window: ResultWindow::Api,
            filters: TableFilter::default(),
            grid: GridQuery::default(),
        }
    }
}

pub(crate) struct GridQuery<T> {
    pub predicates: Vec<(ValueExtractor<T>, MetricFilter)>,
    pub rank: Option<(ValueExtractor<T>, bool)>,
}

impl<T> Default for GridQuery<T> {
    fn default() -> Self {
        Self {
            predicates: Vec::new(),
            rank: None,
        }
    }
}

impl<T> GridQuery<T> {
    pub(crate) fn matches(&self, row: &T) -> bool {
        self.predicates
            .iter()
            .all(|(value, rule)| rule.matches(&value(row), false).unwrap_or(true))
    }

    pub(crate) fn page(
        self,
        rows: Vec<T>,
        offset: usize,
        limit: usize,
        compare: impl Fn(&T, &T) -> Ordering,
    ) -> (Vec<T>, usize) {
        self.page_for(rows, offset, limit, |_| 0, compare)
    }

    pub(crate) fn page_for(
        self,
        mut rows: Vec<T>,
        offset: usize,
        limit: usize,
        // Coverage must win even when an extra column supplies the sort key.
        tier: impl Fn(&T) -> u8,
        compare: impl Fn(&T, &T) -> Ordering,
    ) -> (Vec<T>, usize) {
        if !self.predicates.is_empty() {
            rows.retain(|row| self.matches(row));
        }
        let Some((extract, ascending)) = self.rank else {
            return ranked_page(rows, offset, limit, |a, b| {
                tier(a).cmp(&tier(b)).then_with(|| compare(a, b))
            });
        };
        // Text and computed cells can be expensive. Evaluate each only once.
        let keyed = rows.into_iter().map(|row| (extract(&row), row)).collect();
        let (page, total) = ranked_page(keyed, offset, limit, |(left, a), (right, b)| {
            tier(a)
                .cmp(&tier(b))
                .then_with(|| compare_values(left, right, ascending))
                .then_with(|| compare(a, b))
        });
        (page.into_iter().map(|(_, row)| row).collect(), total)
    }

    /// Flip Finder and Trends project the fields only after the service's
    /// bounded ranking (200 verified trades / 500 trend rows). Defer the slice
    /// only for queries that actually require those projected fields.
    pub(super) fn projected_window(&self, offset: usize, limit: usize) -> (usize, usize) {
        if self.predicates.is_empty() && self.rank.is_none() {
            (offset, limit)
        } else {
            (0, usize::MAX)
        }
    }
    pub(super) fn projected(
        self,
        mut rows: Vec<T>,
        total: Option<usize>,
        offset: usize,
        limit: usize,
    ) -> (Vec<T>, Option<usize>) {
        if self.predicates.is_empty() && self.rank.is_none() {
            return (rows, total);
        }
        rows.retain(|row| self.matches(row));
        if let Some((extract, ascending)) = self.rank {
            let mut keyed = rows
                .into_iter()
                .map(|row| (extract(&row), row))
                .collect::<Vec<_>>();
            // A stable sort retains the service's deterministic tie-breakers.
            keyed.sort_by(|(a, _), (b, _)| compare_values(a, b, ascending));
            rows = keyed.into_iter().map(|(_, row)| row).collect();
        }
        let count = rows.len();
        (
            rows.into_iter().skip(offset).take(limit).collect(),
            Some(count),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use ultros_grid_core::metrics::GridValue;

    #[test]
    fn coverage_precedes_an_extra_sort_in_either_direction() {
        for ascending in [true, false] {
            let grid = GridQuery {
                predicates: vec![],
                rank: Some((
                    Arc::new(|row: &i32| GridValue::Number(f64::from(*row))),
                    ascending,
                )),
            };
            let (page, total) = grid.page_for(
                vec![0, 3, 2, 1],
                0,
                4,
                |v| u8::from(*v == 0 || *v == 3),
                Ord::cmp,
            );
            assert_eq!(total, 4);
            let expected = if ascending {
                [1, 2, 0, 3]
            } else {
                [2, 1, 3, 0]
            };
            assert_eq!(page, expected);
        }
    }

    #[test]
    fn predicates_and_missing_last_run_before_paging_and_export() {
        let value: ValueExtractor<i32> = Arc::new(|row| GridValue::Number(f64::from(*row)));
        let plan = || GridQuery {
            predicates: vec![(value.clone(), MetricFilter::range(Some("27".into()), None))],
            rank: Some((
                Arc::new(|r: &i32| {
                    if *r == 100 {
                        GridValue::Missing
                    } else {
                        GridValue::Number(f64::from(r / 2))
                    }
                }),
                false,
            )),
        };
        let data = || (0..=100).collect::<Vec<i32>>();
        let (all, total) = plan().page(data(), 0, usize::MAX, Ord::cmp);
        assert_eq!(total, 74);
        assert_eq!(&all[..3], &[98, 99, 96]);
        assert_eq!(all.last(), Some(&100));
        for offset in [0, 40, 80] {
            let (normal, count) = plan().page(data(), offset, 40, Ord::cmp);
            assert_eq!(count, total);
            assert_eq!(
                normal,
                all.iter()
                    .skip(offset)
                    .take(40)
                    .copied()
                    .collect::<Vec<_>>()
            );
            assert_eq!(plan().projected_window(offset, 40), (0, usize::MAX));
            assert_eq!(
                plan().projected(data(), Some(101), offset, 40),
                (normal, Some(total))
            );
        }
        let original = GridQuery::<i32>::default();
        assert_eq!(original.projected_window(40, 20), (40, 20));
        assert_eq!(original.projected(vec![8], None, 0, 1), (vec![8], None));
    }
}
