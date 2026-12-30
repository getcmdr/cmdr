//! Tests for one open's shared state: its pull's progress, and who gets it when an abandon
//! and a delivery meet.

use std::sync::atomic::Ordering;
use std::time::Duration;

use cmdr_fs::rt;

use super::ViewerError;
use super::pending_open::{AbandonReason, PendingOpen, PullProgress};
use crate::session_test_support::viewer;

/// The stall watch gives up on an open by how long it's been quiet.
#[test]
fn an_open_is_idle_until_its_pull_records_bytes() {
    let open = PendingOpen::new();
    let opened = rt::now();
    // One tick of the clock is all this waits for.
    while rt::since(opened) == Duration::ZERO {
        std::hint::spin_loop();
    }
    assert!(open.idle_for() > Duration::ZERO);
    assert_eq!(open.pull_progress(), None);

    let before = rt::now();
    open.record_pull(3, Some(10));
    assert!(
        open.idle_for() <= rt::since(before),
        "quiet since the bytes, not since the open"
    );
    assert_eq!(
        open.pull_progress(),
        Some(PullProgress {
            bytes_done: 3,
            bytes_total: Some(10),
            is_check: false,
        })
    );
}

/// A big image takes longer to check than a pull may stay quiet.
#[test]
fn checking_the_image_around_a_file_counts_as_progress_of_its_own_kind() {
    let open = PendingOpen::new();
    let before = rt::now();
    open.record_check(30, 100);
    assert!(open.idle_for() <= rt::since(before));
    let check = PullProgress {
        bytes_done: 30,
        bytes_total: Some(100),
        is_check: true,
    };
    assert_eq!(open.pull_progress(), Some(check));
    open.record_pull(0, Some(10));
    assert!(open.pull_progress().is_some_and(|progress| !progress.is_check));
}

/// A compare pulls two files in one open: the second reports from zero.
#[test]
fn a_second_pull_doesnt_show_the_first_ones_progress() {
    let open = PendingOpen::new();
    open.record_pull(10, Some(10));
    open.clear_pull_progress();
    assert_eq!(open.pull_progress(), None);
}

/// The first reason stands, and everyone who asks gets it: the pull loop's flag, its error,
/// and the delivery that comes too late.
#[test]
fn an_abandoned_open_answers_its_first_reason() {
    let open = PendingOpen::new();
    assert!(!open.abandoned_flag().load(Ordering::Relaxed));
    assert!(open.abandoned_error().is_none());
    assert!(open.abandon(AbandonReason::StoppedResponding));
    assert!(open.abandon(AbandonReason::Cancelled));

    assert!(open.abandoned_flag().load(Ordering::Relaxed));
    assert!(matches!(open.abandoned_error(), Some(ViewerError::StoppedResponding)));
    let late = open.deliver(|| panic!("nobody takes this session"));
    assert!(matches!(late, Err(ViewerError::StoppedResponding)));
}

#[test]
fn a_delivered_open_cant_be_abandoned() {
    let open = PendingOpen::new();
    open.deliver(|| {}).unwrap();
    assert!(!open.abandon(AbandonReason::Cancelled));
    assert!(open.abandoned_error().is_none());
}

/// A window has one open at a time: a newer one stops the older, whose own end then leaves
/// the newer one in place.
#[test]
fn a_newer_open_for_a_window_replaces_the_older() {
    let label = "viewer-pending-replaced";
    let older = viewer().begin_pending_open(label);
    let newer = viewer().begin_pending_open(label);
    assert!(matches!(older.abandoned_error(), Some(ViewerError::Cancelled)));
    assert!(newer.abandoned_error().is_none());

    viewer().end_pending_open(label, &older);
    viewer().close_session_for_window(label);
    assert!(matches!(newer.abandoned_error(), Some(ViewerError::Cancelled)));
}

/// An open whose waiter is done with it is no longer its window's to stop, and one without
/// a window never was.
#[test]
fn an_ended_open_or_one_without_a_window_is_left_alone() {
    let label = "viewer-pending-ended";
    let ended = viewer().begin_pending_open(label);
    viewer().end_pending_open(label, &ended);
    viewer().close_session_for_window(label);
    assert!(ended.abandoned_error().is_none());

    let first = viewer().begin_pending_open("");
    let _second = viewer().begin_pending_open("");
    assert!(first.abandoned_error().is_none());
}
