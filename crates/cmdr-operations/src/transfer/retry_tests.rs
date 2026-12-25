//! The budget as arithmetic, on a paused clock. The copies that spend it are in
//! `volume/silent_server_tests.rs`; a phone's quick tries in
//! `volume/strategy_retry_tests.rs`.

use super::*;
use crate::testing::TestOperations;

const MINUTE: Duration = Duration::from_secs(60);

fn state(engine: &TestOperations) -> WriteOperationState {
    engine.new_operation_state(Duration::from_millis(50))
}

/// allowed-test-sleep: virtual time on a `start_paused` runtime.
async fn pass(time: Duration) {
    tokio::time::advance(time).await;
}

/// The clock runs from the first failure, not from the last byte before it: a
/// Mac that slept for hours would wake to a spent budget without one try.
#[tokio::test(start_paused = true)]
async fn the_clock_starts_at_the_first_failure() {
    let engine = TestOperations::new();
    let state = state(&engine);
    let budget = WaitBudget::new();
    budget.moved(10);
    pass(60 * MINUTE).await;

    budget.failed(&state);

    assert_eq!(budget.stood_still_for(), Duration::ZERO);
    pass(5 * MINUTE).await;
    assert_eq!(budget.stood_still_for(), 5 * MINUTE);
}

/// Bytes sent again stop the clock while they move and prove nothing: only a
/// byte past the furthest one starts the budget over.
#[tokio::test(start_paused = true)]
async fn only_a_new_byte_starts_the_budget_over() {
    let engine = TestOperations::new();
    let state = state(&engine);
    let policy = OutagePolicy::default();
    let budget = WaitBudget::new();
    budget.moved(1_000);
    budget.failed(&state);
    pass(10 * MINUTE).await;
    budget.run_again(&policy, false);

    // An hour of sending the first 1,000 bytes once more costs nothing.
    for sent in 1..=60 {
        budget.moved(sent * 10);
        pass(MINUTE).await;
    }
    budget.moved(1_000);
    assert_eq!(budget.stood_still_for(), 10 * MINUTE);
    budget.failed(&state);
    pass(4 * MINUTE).await;
    assert!(!budget.is_spent(&policy));
    pass(MINUTE).await;
    assert!(budget.is_spent(&policy), "fifteen minutes without a new byte");

    budget.moved(1_001);
    budget.failed(&state);
    assert!(!budget.is_spent(&policy), "one new byte, and it's whole again");
    assert_eq!(budget.stood_still_for(), Duration::ZERO);
}

/// A run that hangs after sending some bytes again costs the time it hung.
#[tokio::test(start_paused = true)]
async fn a_run_that_hangs_after_old_bytes_is_charged_from_its_last_one() {
    let engine = TestOperations::new();
    let state = state(&engine);
    let budget = WaitBudget::new();
    budget.moved(1_000);
    budget.failed(&state);
    budget.run_again(&OutagePolicy::default(), false);
    budget.moved(500);
    pass(3 * MINUTE).await;

    budget.failed(&state);

    assert_eq!(budget.stood_still_for(), 3 * MINUTE);
}

/// Some work reports no bytes: a compress makes its archive for an hour, a move
/// removes ten thousand originals. A run that worked that long before the server
/// dropped it wasn't standing still, so it costs no more than the longest hang.
#[tokio::test(start_paused = true)]
async fn a_long_run_that_reports_no_bytes_is_not_charged_as_a_hang() {
    let engine = TestOperations::new();
    let state = state(&engine);
    let policy = OutagePolicy::default();
    let budget = WaitBudget::new();
    budget.failed(&state);
    pass(2 * MINUTE).await;
    budget.run_again(&policy, true);
    pass(40 * MINUTE).await;

    budget.failed(&state);

    assert!(!budget.is_spent(&policy), "it worked for most of that time");
    assert_eq!(budget.stood_still_for(), 2 * MINUTE + LONGEST_HANG);

    // Runs that hang are charged in full, so they still run out of time.
    for _ in 0..5 {
        budget.run_again(&policy, true);
        pass(2 * MINUTE).await;
        budget.failed(&state);
    }
    assert_eq!(budget.stood_still_for(), 12 * MINUTE + LONGEST_HANG);
    assert!(budget.is_spent(&policy));
}

/// Runs that gain nothing are capped even when they cost no time at all, and a
/// new byte gives them back.
#[tokio::test(start_paused = true)]
async fn runs_that_gain_nothing_are_capped() {
    let engine = TestOperations::new();
    let state = state(&engine);
    let policy = OutagePolicy::default();
    let budget = WaitBudget::new();
    budget.failed(&state);
    for run in 1..=MAX_FRUITLESS_RUNS {
        assert!(!budget.is_spent(&policy), "run {run}");
        budget.run_again(&policy, true);
    }
    assert!(budget.is_spent(&policy));

    budget.moved(1);
    assert!(!budget.is_spent(&policy));
    assert_eq!(budget.runs_again(), MAX_FRUITLESS_RUNS, "the log still tells them all");
}

/// The waits grow, never past half a minute, and a server that came back is
/// asked at once. Together they give one that drops everything it's asked eight
/// minutes.
#[tokio::test(start_paused = true)]
async fn the_waits_grow_and_stay_under_half_a_minute() {
    let policy = OutagePolicy::default();
    let budget = WaitBudget::new();
    assert_eq!(budget.run_again(&policy, true), Duration::ZERO);
    assert_eq!(budget.run_again(&policy, true), FIRST_BACKOFF);
    let budget = WaitBudget::new();
    let waits: Vec<Duration> = (0..MAX_FRUITLESS_RUNS)
        .map(|_| budget.run_again(&policy, false))
        .collect();
    assert_eq!(waits[0], FIRST_BACKOFF);
    assert!(waits.windows(2).all(|pair| pair[0] <= pair[1]), "{waits:?}");
    assert_eq!(waits.last(), Some(&Duration::from_secs(30)));
    let whole: Duration = waits.iter().sum();
    assert!((7 * MINUTE..9 * MINUTE).contains(&whole), "{whole:?}");
}

/// A pause that ended is somebody's go-ahead, whichever step it fell in, so the
/// hour it lasted isn't the server's.
#[tokio::test(start_paused = true)]
async fn a_pause_that_ended_starts_the_budget_over() {
    let engine = TestOperations::new();
    let state = state(&engine);
    let policy = OutagePolicy::default();
    let budget = WaitBudget::new();
    budget.failed(&state);
    budget.run_again(&policy, false);
    state.pause_gate.pause();
    pass(60 * MINUTE).await;
    state.pause_gate.resume();

    budget.failed(&state);

    assert_eq!(budget.stood_still_for(), Duration::ZERO);
    assert!(!budget.is_spent(&policy));
}

/// A volume with no server behind it: 250 ms, 1 s, and that's it.
#[test]
fn a_volume_with_no_server_gets_two_quick_runs() {
    let budget = WaitBudget::new();
    assert_eq!(budget.run_again_quickly(), Some(Duration::from_millis(250)));
    assert_eq!(budget.run_again_quickly(), Some(Duration::from_secs(1)));
    assert_eq!(budget.run_again_quickly(), None);
}
