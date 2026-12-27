//! Sizing a run to a budget, and running it a few jobs at a time.

use std::sync::atomic::{AtomicI64, Ordering};

use futures_util::StreamExt;

/// The run scale in the env var `name`: 1 unless it's a positive number.
pub(crate) fn run_scale(name: &str) -> f64 {
    super::env_number::<f64>(name)
        .filter(|scale| *scale > 0.0)
        .unwrap_or(1.0)
}

/// `runs` times `scale`, rounded, at least one: cuts repeats evenly when a budget can't take them all.
pub(crate) fn scaled_runs(runs: u32, scale: f64) -> u32 {
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "run counts are single digits and the scale is positive"
    )]
    let scaled = (f64::from(runs) * scale).round() as u32;
    scaled.max(1)
}

/// Runs `work` over `jobs`, `width` at a time.
pub(crate) async fn in_flight<J, F: Future<Output = ()>>(jobs: Vec<J>, width: usize, work: impl Fn(J) -> F) {
    futures_util::stream::iter(jobs)
        .map(work)
        .buffer_unordered(width)
        .collect::<Vec<()>>()
        .await;
}

/// The most a results folder may cost. A job asks before it starts, so what's in flight when the cap is reached still
/// ends, and lands past it by at most those jobs.
pub(crate) struct Budget {
    cap_micros: i64,
    spent_micros: AtomicI64,
}

impl Budget {
    /// `cap_micros` in all, of which the folder's earlier sittings spent `already`.
    pub(crate) fn new(cap_micros: i64, already: i64) -> Self {
        Self {
            cap_micros,
            spent_micros: AtomicI64::new(already),
        }
    }

    /// Whether one more job may start.
    pub(crate) fn admits(&self) -> bool {
        self.spent_micros.load(Ordering::Relaxed) < self.cap_micros
    }

    pub(crate) fn note(&self, cost_micros: i64) {
        self.spent_micros.fetch_add(cost_micros, Ordering::Relaxed);
    }
}

mod tests {
    use std::sync::Mutex;

    use super::*;

    #[test]
    fn a_scale_cuts_repeats_and_never_to_none() {
        assert_eq!([1.0, 0.5, 0.01].map(|scale| scaled_runs(10, scale)), [10, 5, 1]);
    }

    #[tokio::test]
    async fn a_budget_stops_the_next_job_and_counts_what_earlier_sittings_spent() {
        let budget = Budget::new(100, 30);
        let ran = Mutex::new(Vec::new());
        in_flight((1..=5).collect(), 1, |job| {
            let (budget, ran) = (&budget, &ran);
            async move {
                if budget.admits() {
                    budget.note(40);
                    ran.lock().expect("no poison in a test").push(job);
                }
            }
        })
        .await;
        assert_eq!(ran.into_inner().expect("no poison in a test"), [1, 2]);
    }
}
