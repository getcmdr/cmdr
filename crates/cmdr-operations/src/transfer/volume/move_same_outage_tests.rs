//! A same-volume move whose share drops while its preflight lists a source's
//! parent waits for the share, the way every other transfer step does
//! (`../volume_outage.rs`), then lists again and renames (cmdr-reports#112).
//!
//! The listing runs before any rename, so it's safe to run twice: these cells
//! pin that it does, and that a share that never comes back reads as the lost
//! connection it is, not a device error.
//!
//! A rename the drop cuts off is settled from both ends once the share is back
//! (`cut_off_rename.rs`, cmdr-reports#131): landed counts as moved, unsent runs
//! again, and a share that stays gone reads as the lost connection.

use cmdr_fs::app_path;
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::super::move_same::move_within_same_volume_with_progress;
use super::*;
use crate::event_sinks::CollectorEventSink;
use crate::outage_slot::OutagePolicy;
use crate::testing::TestOperations;
use crate::transfer::outage_volume_test_support::{OutageVolume, RenameDrop};
use crate::types::WriteOperationError;
use cmdr_fs::testing::wait_until_async;
use cmdr_fs::volume::{InMemoryVolume, Volume};

const WAIT: Duration = Duration::from_secs(10);
const CADENCE: &[Duration] = &[Duration::from_millis(10), Duration::from_millis(20)];

fn outage_state(engine: &TestOperations, budget: Duration) -> Arc<WriteOperationState> {
    Arc::new(
        engine
            .new_operation_state(Duration::from_millis(50))
            .with_outage_policy(OutagePolicy {
                budget,
                cadence: CADENCE,
                poll_every: Duration::from_millis(5),
                attempt_timeout: Duration::from_secs(1),
            }),
    )
}

/// A share holding `/batch/f0.txt` and an empty `/dest`.
async fn share(lane: &str) -> (Arc<InMemoryVolume>, Arc<OutageVolume>) {
    let inner = Arc::new(InMemoryVolume::new("Testnas").with_space_info(10_000_000, 10_000_000));
    inner.create_directory(app_path!("/batch")).await.unwrap();
    inner.create_directory(app_path!("/dest")).await.unwrap();
    inner.create_file(app_path!("/batch/f0.txt"), b"file 0").await.unwrap();
    let share = OutageVolume::wrap(Arc::clone(&inner), lane);
    (inner, share)
}

async fn move_f0(
    engine: &TestOperations,
    op: &str,
    state: &Arc<WriteOperationState>,
    share: &Arc<OutageVolume>,
) -> Result<(), WriteOperationError> {
    let _op = engine.register_state(op, Arc::clone(state));
    move_within_same_volume_with_progress(
        Arc::new(CollectorEventSink::new()),
        op,
        state,
        Arc::clone(share) as Arc<dyn Volume>,
        &crate::testing::app_paths_of(&[PathBuf::from("/batch/f0.txt")]),
        &crate::testing::app_path_of(Path::new("/dest")),
        &VolumeCopyConfig::default(),
    )
    .await
}

/// The share drops as the preflight lists `/batch`. The move waits, lists it
/// again once the share is back, and renames the file.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_parent_listing_the_share_drops_under_waits_and_the_move_completes() {
    let engine = TestOperations::new();
    let (inner, share) = share("outage-same-move-listing").await;
    share.drop_at_listing_of(Path::new("/batch"));
    let state = outage_state(&engine, Duration::from_secs(30));
    {
        let state = Arc::clone(&state);
        let share = Arc::clone(&share);
        tokio::spawn(async move {
            wait_until_async(WAIT, "the move to wait for the share", || {
                state.outage.waiting_for().is_some()
            })
            .await;
            share.become_reachable();
        });
    }

    move_f0(&engine, "outage-same-move-listing", &state, &share)
        .await
        .expect("a share that comes back within the budget must not fail the move");

    assert!(
        share.reconnect_attempts() >= 1,
        "the share really dropped under the listing"
    );
    assert_eq!(
        share.listings_of(Path::new("/batch")),
        2,
        "the dropped listing ran again"
    );
    assert!(!inner.exists(app_path!("/batch/f0.txt")).await, "the source moved away");
    assert!(inner.exists(app_path!("/dest/f0.txt")).await, "and arrived");
}

/// The share never comes back: after the budget, the move stops with "Lost the
/// connection to Testnas", the folder it was listing as context, and nothing
/// renamed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_parent_listing_whose_share_stays_gone_says_it_lost_the_connection() {
    let engine = TestOperations::new();
    let (inner, share) = share("outage-same-move-gone").await;
    share.drop_at_listing_of(Path::new("/batch"));
    let state = outage_state(&engine, Duration::from_millis(300));

    let error = move_f0(&engine, "outage-same-move-gone", &state, &share)
        .await
        .expect_err("a share that never comes back still fails the move");

    assert!(
        matches!(
            &error,
            WriteOperationError::ServerConnectionLost { path, volume_name, gave_up_after_secs: Some(_) }
                if path == "/batch" && volume_name == "Testnas"
        ),
        "the connection is the cause, named with the wait: {error:?}"
    );
    assert!(share.reconnect_attempts() > 1, "after really trying");
    assert!(inner.exists(app_path!("/batch/f0.txt")).await, "nothing moved");
}

/// Brings the share back once the move is waiting for it.
fn reachable_once_waited_for(state: &Arc<WriteOperationState>, share: &Arc<OutageVolume>) {
    let state = Arc::clone(state);
    let share = Arc::clone(share);
    tokio::spawn(async move {
        wait_until_async(WAIT, "the move to wait for the share", || {
            state.outage.waiting_for().is_some()
        })
        .await;
        share.become_reachable();
    });
}

/// A share holding the folder `/batch/photos` (with a file in it) and an empty
/// `/dest`.
async fn share_with_a_folder(lane: &str) -> (Arc<InMemoryVolume>, Arc<OutageVolume>) {
    let inner = Arc::new(InMemoryVolume::new("Testnas").with_space_info(10_000_000, 10_000_000));
    inner.create_directory(app_path!("/batch")).await.unwrap();
    inner.create_directory(app_path!("/batch/photos")).await.unwrap();
    inner
        .create_file(app_path!("/batch/photos/p0.jpg"), b"photo 0")
        .await
        .unwrap();
    inner.create_directory(app_path!("/dest")).await.unwrap();
    let share = OutageVolume::wrap(Arc::clone(&inner), lane);
    (inner, share)
}

async fn move_photos(
    engine: &TestOperations,
    op: &str,
    state: &Arc<WriteOperationState>,
    share: &Arc<OutageVolume>,
) -> Result<(), WriteOperationError> {
    let _op = engine.register_state(op, Arc::clone(state));
    move_within_same_volume_with_progress(
        Arc::new(CollectorEventSink::new()),
        op,
        state,
        Arc::clone(share) as Arc<dyn Volume>,
        &crate::testing::app_paths_of(&[PathBuf::from("/batch/photos")]),
        &crate::testing::app_path_of(Path::new("/dest")),
        &VolumeCopyConfig::default(),
    )
    .await
}

/// ERR-QYM6X: the server performs the folder's rename, and the session dies
/// before its reply arrives. Once the share is back, the source is gone and
/// the folder is at the destination, so the move is done, ❌ never a
/// `device_disconnected` failure.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rename_the_server_performed_before_the_session_died_counts_as_moved() {
    let engine = TestOperations::new();
    let (inner, share) = share_with_a_folder("outage-same-move-landed").await;
    share.drop_at_rename_of(Path::new("/batch/photos"), RenameDrop::AfterTheServerPerformsIt);
    let state = outage_state(&engine, Duration::from_secs(30));
    reachable_once_waited_for(&state, &share);

    move_photos(&engine, "outage-same-move-landed", &state, &share)
        .await
        .expect("a rename that landed before the session died is a finished move");

    assert!(
        share.reconnect_attempts() >= 1,
        "the session really died under the rename"
    );
    assert!(!inner.exists(app_path!("/batch/photos")).await, "the source moved away");
    assert!(
        inner.exists(app_path!("/dest/photos/p0.jpg")).await,
        "and arrived whole"
    );
}

/// The same lost reply on a child's rename inside a folder merge (the
/// destination already holds `photos`): settled from both ends, so the merge
/// finishes and the emptied source folder goes.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_merged_childs_rename_the_server_performed_counts_as_moved() {
    let engine = TestOperations::new();
    let (inner, share) = share_with_a_folder("outage-same-move-merge-landed").await;
    inner.create_directory(app_path!("/dest/photos")).await.unwrap();
    share.drop_at_rename_of(Path::new("/batch/photos/p0.jpg"), RenameDrop::AfterTheServerPerformsIt);
    let state = outage_state(&engine, Duration::from_secs(30));
    reachable_once_waited_for(&state, &share);

    move_photos(&engine, "outage-same-move-merge-landed", &state, &share)
        .await
        .expect("a child rename that landed before the session died is part of a finished merge");

    assert!(
        share.reconnect_attempts() >= 1,
        "the session really died under the child's rename"
    );
    assert!(
        inner.exists(app_path!("/dest/photos/p0.jpg")).await,
        "the child arrived"
    );
    assert!(
        !inner.exists(app_path!("/batch/photos")).await,
        "and the emptied source folder went"
    );
}

/// The session dies before the server sees the rename: once the share is
/// back, the source is still there, so the rename runs again and the move
/// finishes.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rename_the_drop_stopped_before_the_server_saw_it_runs_again() {
    let engine = TestOperations::new();
    let (inner, share) = share_with_a_folder("outage-same-move-unsent").await;
    share.drop_at_rename_of(Path::new("/batch/photos"), RenameDrop::BeforeTheServerSeesIt);
    let state = outage_state(&engine, Duration::from_secs(30));
    reachable_once_waited_for(&state, &share);

    move_photos(&engine, "outage-same-move-unsent", &state, &share)
        .await
        .expect("a rename the server never saw runs again once the share is back");

    assert!(
        share.reconnect_attempts() >= 1,
        "the session really died under the rename"
    );
    assert!(!inner.exists(app_path!("/batch/photos")).await, "the source moved away");
    assert!(
        inner.exists(app_path!("/dest/photos/p0.jpg")).await,
        "and arrived whole"
    );
}

/// The share never comes back after the cut-off rename: nothing can say
/// whether it landed, so the move reads as the lost connection it is, naming
/// the item and the server, ❌ never a device that left.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cut_off_rename_whose_share_stays_gone_says_it_lost_the_connection() {
    let engine = TestOperations::new();
    let (inner, share) = share_with_a_folder("outage-same-move-rename-gone").await;
    share.drop_at_rename_of(Path::new("/batch/photos"), RenameDrop::AfterTheServerPerformsIt);
    let state = outage_state(&engine, Duration::from_millis(300));

    let error = move_photos(&engine, "outage-same-move-rename-gone", &state, &share)
        .await
        .expect_err("a share that never comes back can't confirm the move");

    assert!(
        matches!(
            &error,
            WriteOperationError::ServerConnectionLost { path, volume_name, gave_up_after_secs: Some(_) }
                if path == "/batch/photos" && volume_name == "Testnas"
        ),
        "the connection is the cause, named with the wait: {error:?}"
    );
    assert!(inner.exists(app_path!("/dest/photos")).await, "the server did move it");
}

/// ERR-QYM6X's Retry: the source is gone and an item of its name is already
/// at the destination (an earlier move landed). The move says exactly that,
/// ❌ never "source not found", which sends the person hunting for lost data.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_retry_whose_item_is_already_at_the_destination_says_so() {
    let engine = TestOperations::new();
    let (inner, share) = share_with_a_folder("outage-same-move-retry").await;
    inner
        .rename(app_path!("/batch/photos"), app_path!("/dest/photos"), false)
        .await
        .unwrap();
    let state = outage_state(&engine, Duration::from_secs(30));

    let error = move_photos(&engine, "outage-same-move-retry", &state, &share)
        .await
        .expect_err("nothing is left to move");

    assert!(
        matches!(
            &error,
            WriteOperationError::SourceAlreadyAtDestination { path, destination }
                if path == "/batch/photos" && destination == "/dest/photos"
        ),
        "the item is named where it is: {error:?}"
    );
    assert!(
        inner.exists(app_path!("/dest/photos/p0.jpg")).await,
        "and it stays there"
    );
}

/// The source is gone and nothing of its name is at the destination: that
/// stays "source not found".
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_source_gone_from_both_ends_stays_not_found() {
    let engine = TestOperations::new();
    let (inner, share) = share_with_a_folder("outage-same-move-gone-both").await;
    inner.delete(app_path!("/batch/photos/p0.jpg")).await.unwrap();
    inner.delete_directory(app_path!("/batch/photos"), None).await.unwrap();
    let state = outage_state(&engine, Duration::from_secs(30));

    let error = move_photos(&engine, "outage-same-move-gone-both", &state, &share)
        .await
        .expect_err("nothing is left to move");

    assert!(
        matches!(&error, WriteOperationError::SourceNotFound { path } if path == "/batch/photos"),
        "{error:?}"
    );
}

/// The share drops as the move asks what's at the folder's destination name.
/// That look is a read, safe to run twice, so the move waits for the share,
/// looks again, and renames.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_destination_probe_the_share_drops_under_waits_and_the_move_completes() {
    let engine = TestOperations::new();
    let (inner, share) = share_with_a_folder("outage-same-move-dest-probe").await;
    // The first look is the driver's pre-check (already waited); the second is
    // the item's own probe.
    share.drop_at_nth_stat_of(Path::new("/dest/photos"), 1);
    let state = outage_state(&engine, Duration::from_secs(30));
    reachable_once_waited_for(&state, &share);

    move_photos(&engine, "outage-same-move-dest-probe", &state, &share)
        .await
        .expect("a probe the share dropped under runs again once it's back");

    assert!(
        share.reconnect_attempts() >= 1,
        "the share really dropped under the probe"
    );
    assert!(!inner.exists(app_path!("/batch/photos")).await, "the source moved away");
    assert!(
        inner.exists(app_path!("/dest/photos/p0.jpg")).await,
        "and arrived whole"
    );
}

/// The share drops as a folder merge lists the source level it's about to
/// move child by child: the merge waits, lists it again, and finishes.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_merge_level_listing_the_share_drops_under_waits_and_the_merge_completes() {
    let engine = TestOperations::new();
    let (inner, share) = share_with_a_folder("outage-same-move-merge-listing").await;
    inner.create_directory(app_path!("/dest/photos")).await.unwrap();
    share.drop_at_listing_of(Path::new("/batch/photos"));
    let state = outage_state(&engine, Duration::from_secs(30));
    reachable_once_waited_for(&state, &share);

    move_photos(&engine, "outage-same-move-merge-listing", &state, &share)
        .await
        .expect("a level listing the share dropped under runs again once it's back");

    assert!(
        share.reconnect_attempts() >= 1,
        "the share really dropped under the listing"
    );
    assert!(
        inner.exists(app_path!("/dest/photos/p0.jpg")).await,
        "the child arrived"
    );
    assert!(
        !inner.exists(app_path!("/batch/photos")).await,
        "and the emptied source folder went"
    );
}
