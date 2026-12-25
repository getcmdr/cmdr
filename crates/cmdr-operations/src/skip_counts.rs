//! Items per typed reason, summed from completion events: a synchronize run's (`synchronize/tally.rs`),
//! which adds up what its parts left out. Each engine's own counts are `endings.rs`'s.

use cmdr_operation_log::types::SkipReason;

use super::types::SkipReasonCount;

/// Items per typed reason, in the order each reason first came up.
// DEFAULT-OK: nothing counted yet, which is every operation's start.
#[derive(Debug, Clone, Default)]
pub(crate) struct ReasonCounts(Vec<SkipReasonCount>);

impl ReasonCounts {
    /// Counts `items` more left out for `reason`. Nothing for a skip that has none.
    pub(crate) fn add(&mut self, reason: Option<SkipReason>, items: usize) {
        let Some(reason) = reason.filter(|_| items > 0) else {
            return;
        };
        match self.0.iter_mut().find(|counted| counted.reason == reason) {
            Some(counted) => counted.count += items,
            None => self.0.push(SkipReasonCount { reason, count: items }),
        }
    }

    /// How many items `reason` counts so far.
    pub(crate) fn of(&self, reason: SkipReason) -> usize {
        self.0
            .iter()
            .find(|counted| counted.reason == reason)
            .map_or(0, |counted| counted.count)
    }

    pub(crate) fn into_counts(self) -> Vec<SkipReasonCount> {
        self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_reason_counts_its_items_and_a_skip_without_one_counts_nowhere() {
        let mut counts = ReasonCounts::default();
        counts.add(Some(SkipReason::NoContent), 1);
        counts.add(None, 5);
        counts.add(Some(SkipReason::NameRefused), 3);
        counts.add(Some(SkipReason::NoContent), 2);
        counts.add(Some(SkipReason::Drift), 0);
        let count = |reason, count| SkipReasonCount { reason, count };
        assert_eq!(
            counts.into_counts(),
            [count(SkipReason::NoContent, 3), count(SkipReason::NameRefused, 3)]
        );
    }
}
