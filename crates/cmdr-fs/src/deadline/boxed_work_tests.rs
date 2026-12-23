//! The helpers that take a future box it at the call (`DETAILS.md` § "The work is boxed"): what they
//! return stays small however big the work is, and the work still waits for the first poll.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use super::*;

const WORK: usize = 64 * 1024;
/// Room for the helper's own state (a timer, a join handle), far under the work's.
const RETURNED_MAX: usize = 1024;

/// Work that holds [`WORK`] bytes across an await, so its future is at least that big.
async fn big_work(started: Arc<AtomicBool>) -> Result<u8, DeadlineError> {
    started.store(true, Ordering::SeqCst);
    let held = [7u8; WORK];
    tokio::task::yield_now().await;
    Ok(std::hint::black_box(&held)[WORK - 1])
}

fn unexpected(detail: String) -> DeadlineError {
    DeadlineError::Unexpected { detail }
}

#[tokio::test]
async fn a_helpers_future_stays_small_and_starts_nothing_until_polled() {
    let started = Arc::new(AtomicBool::new(false));
    let limit = Duration::from_secs(5);
    let deadline = Deadline::new(limit);
    assert!(
        size_of_val(&big_work(Arc::clone(&started))) >= WORK,
        "the fixture is big"
    );

    let typed = timeout_detached_typed(
        limit,
        || DeadlineError::TimedOut,
        unexpected,
        big_work(Arc::clone(&started)),
    );
    let within = timeout_detached_within(
        &deadline,
        || DeadlineError::TimedOut,
        unexpected,
        big_work(Arc::clone(&started)),
    );
    let raced = race_detached(limit, big_work(Arc::clone(&started)));

    for (helper, bytes) in [
        ("timeout_detached_typed", size_of_val(&typed)),
        ("timeout_detached_within", size_of_val(&within)),
        ("race_detached", size_of_val(&raced)),
    ] {
        assert!(
            bytes <= RETURNED_MAX,
            "the work is by value in what {helper} returns: {bytes}"
        );
    }
    tokio::task::yield_now().await;
    assert!(!started.load(Ordering::SeqCst), "the work started before anyone polled");

    assert!(matches!(typed.await, Ok(7)));
    assert!(matches!(within.await, Ok(7)));
    assert!(matches!(raced.await, Raced::Answered(Ok(Ok(7)))));
}
