//! Runs S3 flows on every live account in turn and reports each: what
//! `s3_live_engine_test.rs` and the app's cost cell (`s3_cost_integration_test.rs`)
//! share. A caller of [`live_flows!`] names [`Matrix`] and [`Needs`] too.

use std::future::Future;
use std::panic::AssertUnwindSafe;
use std::time::Instant;

use cmdr_s3::volume::testing::S3Target;
use futures_util::FutureExt as _;

/// What a flow needs from an account beyond the account itself.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Needs {
    Nothing,
    /// A second bucket the same key reaches.
    SecondBucket,
}

/// Prints one finding, the line the report is written from.
#[allow(
    clippy::print_stdout,
    reason = "the findings ARE this harness's output, read with `--nocapture`"
)]
pub(super) fn report(account: &str, flow: &str, finding: impl std::fmt::Display) {
    println!("LIVE [{account}] {flow}: {finding}");
}

/// What a panic said, for the finding line.
fn panic_message(payload: &(dyn std::any::Any + Send)) -> String {
    payload
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| payload.downcast_ref::<&str>().map(|s| (*s).to_string()))
        .unwrap_or_else(|| "a panic without a message".to_string())
}

/// Whether `CMDR_S3_LIVE_FLOWS` (comma-separated pieces of flow names) lets
/// `name` run: every flow when it's unset. A provider with a daily request
/// cap (B2) reruns one flow without paying for the rest of its cell.
fn flow_wanted(name: &str) -> bool {
    match std::env::var("CMDR_S3_LIVE_FLOWS") {
        Ok(pieces) if !pieces.trim().is_empty() => pieces
            .split(',')
            .map(str::trim)
            .any(|piece| !piece.is_empty() && name.contains(piece)),
        _ => true,
    }
}

/// The flows of one cell, run on every live account; fails once at the end
/// with every pair that failed.
pub(super) struct Matrix {
    failures: Vec<String>,
}

impl Matrix {
    /// Also routes the app's and the backend's `log` lines to stderr under
    /// `RUST_LOG` (`RUST_LOG=copy=debug,volume=debug ./live-engine.sh …`), the
    /// way a live failure gets explained.
    pub(super) fn new() -> Self {
        let _ = env_logger::builder().is_test(true).try_init();
        Self { failures: Vec::new() }
    }

    /// Runs `flow` on `target`, reports it, and cleans the run's prefix.
    pub(super) async fn run<F, Fut>(&mut self, target: &S3Target, name: &str, needs: Needs, flow: F)
    where
        F: FnOnce(S3Target) -> Fut,
        Fut: Future<Output = ()>,
    {
        if !flow_wanted(name) {
            return;
        }
        if needs == Needs::SecondBucket && target.bucket_2().is_none() {
            report(target.name(), name, "skipped: no second bucket");
            return;
        }
        let started = Instant::now();
        let outcome = AssertUnwindSafe(flow(target.clone())).catch_unwind().await;
        let took = format!("{:.1} s", started.elapsed().as_secs_f64());
        // A cleanup that can't reach the account is a finding too, never the
        // end of the other pairs.
        if let Err(payload) = AssertUnwindSafe(target.clean_run()).catch_unwind().await {
            let message = panic_message(payload.as_ref());
            report(target.name(), name, format!("cleanup FAILED: {message}"));
            self.failures
                .push(format!("[{}] {name} cleanup: {message}", target.name()));
        }
        match outcome {
            Ok(()) => report(target.name(), name, format!("ok in {took}")),
            Err(payload) => {
                let message = panic_message(payload.as_ref());
                report(target.name(), name, format!("FAILED in {took}: {message}"));
                self.failures.push(format!("[{}] {name}: {message}", target.name()));
            }
        }
    }

    pub(super) fn finish(self) {
        assert!(
            self.failures.is_empty(),
            "{} live flow(s) failed:\n{}",
            self.failures.len(),
            self.failures.join("\n")
        );
    }
}

/// Runs `flows` on every live account, account by account.
macro_rules! live_flows {
    ($($name:literal, $needs:expr, $flow:expr;)+) => {{
        let mut matrix = Matrix::new();
        for target in S3Target::live_all() {
            $( matrix.run(&target, $name, $needs, $flow).await; )+
        }
        matrix.finish();
    }};
}

pub(super) use live_flows;
