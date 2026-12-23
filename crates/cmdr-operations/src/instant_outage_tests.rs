//! An instant op whose share drops under its one call waits for the share,
//! then settles what the call did (#571): landed counts as done, unsent runs
//! again, a name someone else took reads as taken, and a share that stays
//! gone, or a person who cancels, ends it with that answer.
//!
//! The first cells drive the module with a shrunk outage budget; the last ones
//! go through the managed ops themselves (`rename_managed`,
//! `create_directory_managed`, `create_file_managed`) on the default policy, to
//! pin that the op's own state is the one that waits and that the queue's
//! Cancel reaches it.

use cmdr_fs::app_path;
use cmdr_fs::app_path::AppPathBuf;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use super::*;
use crate::mutation_error::MutationError;
use crate::outage_slot::OutagePolicy;
use crate::testing::TestOperations;
use crate::transfer::outage_volume_test_support::{OutageVolume, RenameDrop};
use crate::transfer::silent_server_test_support::SilentServer;
use cmdr_fs::testing::wait_until_async;
use cmdr_fs::volume::{BackendKind, InMemoryVolume};
use cmdr_operation_log::types::{Initiator, OperationId};

const SECOND: Duration = Duration::from_secs(1);
const WAIT: Duration = Duration::from_secs(10);
const CADENCE: &[Duration] = &[Duration::from_millis(10), Duration::from_millis(20)];

/// Lets `time` go by on a cell's paused clock.
async fn pass(time: Duration) {
    // allowed-test-sleep: virtual time on a `start_paused` runtime, so nothing really waits.
    tokio::time::sleep(time).await;
}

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

/// A share holding `/docs/a.txt` ("aaa") and `/docs/b.txt` ("bbbb").
async fn share(lane: &str) -> (Arc<InMemoryVolume>, Arc<OutageVolume>) {
    let inner = Arc::new(InMemoryVolume::new("Testnas"));
    inner.create_directory(app_path!("/docs")).await.unwrap();
    inner.create_file(app_path!("/docs/a.txt"), b"aaa").await.unwrap();
    inner.create_file(app_path!("/docs/b.txt"), b"bbbb").await.unwrap();
    let share = OutageVolume::wrap(Arc::clone(&inner), lane);
    (inner, share)
}

/// Brings the share back once `state` is waiting for it.
fn reachable_once_waited_for(state: &Arc<WriteOperationState>, share: &Arc<OutageVolume>) {
    let state = Arc::clone(state);
    let share = Arc::clone(share);
    tokio::spawn(async move {
        wait_until_async(WAIT, "the op to wait for the share", || {
            state.outage.waiting_for().is_some()
        })
        .await;
        share.become_reachable();
    });
}

fn dyn_volume(share: &Arc<OutageVolume>) -> Arc<dyn Volume> {
    Arc::clone(share) as Arc<dyn Volume>
}

async fn size_of(inner: &InMemoryVolume, path: &AppPath) -> Option<u64> {
    inner.get_metadata(path).await.ok().and_then(|entry| entry.size)
}

// ---- rename ----

/// The drop came before the server saw the rename: once the share is back,
/// the source is still there, so the rename runs again and lands.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rename_the_server_never_saw_runs_again_once_the_share_is_back() {
    let engine = TestOperations::new();
    let (inner, share) = share("instant-rename-unsent").await;
    share.drop_at_rename(0, RenameDrop::BeforeTheServerSeesIt);
    let state = outage_state(&engine, Duration::from_secs(30));
    reachable_once_waited_for(&state, &share);

    rename_riding_out_drops(
        &state,
        None,
        &dyn_volume(&share),
        app_path!("/docs/a.txt"),
        app_path!("/docs/c.txt"),
        false,
    )
    .await
    .expect("a share that comes back within the budget must not fail the rename");

    assert!(share.reconnect_attempts() >= 1, "the share really dropped");
    assert!(!inner.exists(app_path!("/docs/a.txt")).await, "the source is gone");
    assert_eq!(size_of(&inner, app_path!("/docs/c.txt")).await, Some(3), "and arrived");
}

/// The server performed the rename and the drop swallowed its reply: the
/// settle sees it landed and counts it as done. A second run would have met
/// the source gone and refused.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rename_that_landed_unconfirmed_counts_as_done() {
    let engine = TestOperations::new();
    let (inner, share) = share("instant-rename-landed").await;
    share.drop_at_rename(0, RenameDrop::AfterTheServerPerformsIt);
    let state = outage_state(&engine, Duration::from_secs(30));
    reachable_once_waited_for(&state, &share);

    rename_riding_out_drops(
        &state,
        None,
        &dyn_volume(&share),
        app_path!("/docs/a.txt"),
        app_path!("/docs/c.txt"),
        false,
    )
    .await
    .expect("a rename the server performed is done, whatever the reply");

    assert!(!inner.exists(app_path!("/docs/a.txt")).await);
    assert_eq!(size_of(&inner, app_path!("/docs/c.txt")).await, Some(3));
}

/// A forced rename onto an occupied name that landed unconfirmed: done, with
/// the source's bytes at the name.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_forced_rename_that_landed_unconfirmed_counts_as_done() {
    let engine = TestOperations::new();
    let (inner, share) = share("instant-rename-forced").await;
    share.drop_at_rename(0, RenameDrop::AfterTheServerPerformsIt);
    let state = outage_state(&engine, Duration::from_secs(30));
    reachable_once_waited_for(&state, &share);

    rename_riding_out_drops(
        &state,
        None,
        &dyn_volume(&share),
        app_path!("/docs/a.txt"),
        app_path!("/docs/b.txt"),
        true,
    )
    .await
    .expect("the forced rename landed");

    assert!(!inner.exists(app_path!("/docs/a.txt")).await);
    assert_eq!(
        size_of(&inner, app_path!("/docs/b.txt")).await,
        Some(3),
        "a.txt's bytes replaced b.txt's"
    );
}

/// The share never comes back: after the budget the rename ends with the
/// transport's own answer, the same one a drop gave before, and nothing moved.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rename_whose_share_stays_gone_ends_with_the_drop() {
    let engine = TestOperations::new();
    let (inner, share) = share("instant-rename-gone").await;
    share.drop_at_rename(0, RenameDrop::BeforeTheServerSeesIt);
    let state = outage_state(&engine, Duration::from_millis(300));

    let error = rename_riding_out_drops(
        &state,
        None,
        &dyn_volume(&share),
        app_path!("/docs/a.txt"),
        app_path!("/docs/c.txt"),
        false,
    )
    .await
    .expect_err("a share that never comes back still fails the rename");

    assert!(error.transport_fault().is_some(), "the drop is the answer: {error:?}");
    assert!(share.reconnect_attempts() > 1, "after really trying");
    assert!(inner.exists(app_path!("/docs/a.txt")).await, "nothing moved");
}

/// A refusal is the answer at once: no wait, no second look.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_rename_is_answered_at_once() {
    let engine = TestOperations::new();
    let (_inner, share) = share("instant-rename-refused").await;
    let state = outage_state(&engine, Duration::from_secs(30));

    let error = rename_riding_out_drops(
        &state,
        None,
        &dyn_volume(&share),
        app_path!("/docs/a.txt"),
        app_path!("/docs/b.txt"),
        false,
    )
    .await
    .expect_err("a taken name refuses");

    assert!(matches!(error, VolumeError::AlreadyExists(_)), "{error:?}");
    assert_eq!(share.reconnect_attempts(), 0, "nothing to wait for");
}

// ---- new folder, new file ----

/// A new folder the server never saw is made once the share is back.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_folder_the_server_never_saw_is_made_once_the_share_is_back() {
    let engine = TestOperations::new();
    let (inner, share) = share("instant-mkdir-unsent").await;
    share.drop_at_create_of(Path::new("/docs/new"), RenameDrop::BeforeTheServerSeesIt);
    let state = outage_state(&engine, Duration::from_secs(30));
    reachable_once_waited_for(&state, &share);

    create_riding_out_drops(
        &state,
        None,
        &dyn_volume(&share),
        app_path!("/docs/new"),
        CreatedKind::Folder,
    )
    .await
    .expect("a share that comes back within the budget must not fail the new folder");

    assert!(share.reconnect_attempts() >= 1, "the share really dropped");
    assert!(inner.is_directory(app_path!("/docs/new")).await.unwrap());
}

/// A new folder the server made before the drop swallowed its reply counts as
/// made. A second run would have refused it as taken.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_folder_that_landed_unconfirmed_counts_as_made() {
    let engine = TestOperations::new();
    let (inner, share) = share("instant-mkdir-landed").await;
    share.drop_at_create_of(Path::new("/docs/new"), RenameDrop::AfterTheServerPerformsIt);
    let state = outage_state(&engine, Duration::from_secs(30));
    reachable_once_waited_for(&state, &share);

    create_riding_out_drops(
        &state,
        None,
        &dyn_volume(&share),
        app_path!("/docs/new"),
        CreatedKind::Folder,
    )
    .await
    .expect("a folder the server made is made, whatever the reply");

    assert!(inner.is_directory(app_path!("/docs/new")).await.unwrap());
}

/// A new file the server made before the drop swallowed its reply counts as
/// made.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_file_that_landed_unconfirmed_counts_as_made() {
    let engine = TestOperations::new();
    let (inner, share) = share("instant-mkfile-landed").await;
    share.drop_at_create_of(Path::new("/docs/new.txt"), RenameDrop::AfterTheServerPerformsIt);
    let state = outage_state(&engine, Duration::from_secs(30));
    reachable_once_waited_for(&state, &share);

    create_riding_out_drops(
        &state,
        None,
        &dyn_volume(&share),
        app_path!("/docs/new.txt"),
        CreatedKind::EmptyFile,
    )
    .await
    .expect("a file the server made is made, whatever the reply");

    assert_eq!(size_of(&inner, app_path!("/docs/new.txt")).await, Some(0));
}

/// Someone else put a file at the new folder's name while the share was out:
/// the folder never landed, and the name reads as taken, ❌ never as made.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_folder_whose_name_someone_else_took_during_the_drop_reads_as_taken() {
    let engine = TestOperations::new();
    let (inner, share) = share("instant-mkdir-taken").await;
    share.drop_at_create_of(Path::new("/docs/new"), RenameDrop::BeforeTheServerSeesIt);
    let state = outage_state(&engine, Duration::from_secs(30));
    {
        let state = Arc::clone(&state);
        let share = Arc::clone(&share);
        let inner = Arc::clone(&inner);
        tokio::spawn(async move {
            wait_until_async(WAIT, "the op to wait for the share", || {
                state.outage.waiting_for().is_some()
            })
            .await;
            inner.create_file(app_path!("/docs/new"), b"theirs").await.unwrap();
            share.become_reachable();
        });
    }

    let error = create_riding_out_drops(
        &state,
        None,
        &dyn_volume(&share),
        app_path!("/docs/new"),
        CreatedKind::Folder,
    )
    .await
    .expect_err("a file at the name is not our folder");

    assert!(matches!(error, VolumeError::AlreadyExists(_)), "{error:?}");
    assert_eq!(
        size_of(&inner, app_path!("/docs/new")).await,
        Some(6),
        "their file is untouched"
    );
}

/// Someone else saved a file with content at the new file's name during the
/// drop: not ours (ours is empty), so the name reads as taken.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_file_whose_name_holds_someone_elses_bytes_reads_as_taken() {
    let engine = TestOperations::new();
    let (inner, share) = share("instant-mkfile-taken").await;
    share.drop_at_create_of(Path::new("/docs/new.txt"), RenameDrop::BeforeTheServerSeesIt);
    let state = outage_state(&engine, Duration::from_secs(30));
    {
        let state = Arc::clone(&state);
        let share = Arc::clone(&share);
        let inner = Arc::clone(&inner);
        tokio::spawn(async move {
            wait_until_async(WAIT, "the op to wait for the share", || {
                state.outage.waiting_for().is_some()
            })
            .await;
            inner.create_file(app_path!("/docs/new.txt"), b"theirs").await.unwrap();
            share.become_reachable();
        });
    }

    let error = create_riding_out_drops(
        &state,
        None,
        &dyn_volume(&share),
        app_path!("/docs/new.txt"),
        CreatedKind::EmptyFile,
    )
    .await
    .expect_err("someone else's file is not our new file");

    assert!(matches!(error, VolumeError::AlreadyExists(_)), "{error:?}");
    assert_eq!(size_of(&inner, app_path!("/docs/new.txt")).await, Some(6));
}

// ---- through the managed ops ----

/// The share registered on `engine` under `id`.
async fn registered_share(engine: &TestOperations, id: &str) -> (Arc<InMemoryVolume>, Arc<OutageVolume>) {
    let (inner, share) = share(id).await;
    engine.volumes().register(id, dyn_volume(&share));
    (inner, share)
}

/// The one instant op on `engine`'s queue, once its state is waiting for a share.
async fn waiting_instant_op(engine: &TestOperations) -> OperationId {
    let mut waiting = None;
    wait_until_async(WAIT, "the instant op to wait for the share", || {
        waiting = engine.manager().list().into_iter().find_map(|row| {
            let id = OperationId::from_wire(row.operation_id.as_str());
            let state = engine.registry().get(&id)?;
            state.outage.waiting_for().is_some().then_some(id)
        });
        waiting.is_some()
    })
    .await;
    waiting.expect("found while waiting")
}

/// A rename the drop cut off after the server performed it, through
/// `rename_managed`: the op's own state waits, and a pane's reconnect (someone
/// else's) ends the wait, which settles the rename as done.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_managed_rename_rides_out_a_drop_and_reports_the_rename_it_made() {
    let engine = TestOperations::new();
    let (inner, share) = registered_share(&engine, "instant-managed-rename").await;
    share.drop_at_rename(0, RenameDrop::AfterTheServerPerformsIt);

    let renaming = engine.rename_managed(
        app_path!("/docs/a.txt").to_owned(),
        crate::testing::rename_target(app_path!("/docs/c.txt")),
        false,
        "instant-managed-rename".to_owned(),
        Initiator::User,
    );
    let bring_back = async {
        waiting_instant_op(&engine).await;
        share.reconnected_elsewhere();
    };
    let (renamed, ()) = tokio::join!(renaming, bring_back);

    renamed.expect("a rename that landed before the drop is done");
    assert!(!inner.exists(app_path!("/docs/a.txt")).await);
    assert_eq!(size_of(&inner, app_path!("/docs/c.txt")).await, Some(3));
    assert!(
        engine.manager().list().is_empty(),
        "the instant op's record went with it"
    );
}

/// A new folder and a new file the drop cut off before the server saw them,
/// through the managed ops: each is made once the share is back.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn managed_creates_ride_out_a_drop_and_make_the_entry() {
    let engine = TestOperations::new();
    let (inner, share) = registered_share(&engine, "instant-managed-create").await;
    let id = "instant-managed-create".to_owned();
    let docs: AppPathBuf = app_path!("/docs").to_owned();

    share.drop_at_create_of(Path::new("/docs/new"), RenameDrop::BeforeTheServerSeesIt);
    let creating = engine.create_directory_managed(Some(id.clone()), docs.clone(), "new".to_owned(), Initiator::User);
    let bring_back = async {
        waiting_instant_op(&engine).await;
        share.reconnected_elsewhere();
    };
    let (made, ()) = tokio::join!(creating, bring_back);
    made.expect("the new folder is made once the share is back");
    assert!(inner.is_directory(app_path!("/docs/new")).await.unwrap());

    share.drop_at_create_of(Path::new("/docs/new.txt"), RenameDrop::BeforeTheServerSeesIt);
    let creating = engine.create_file_managed(Some(id), docs, "new.txt".to_owned(), Initiator::User);
    let bring_back = async {
        waiting_instant_op(&engine).await;
        share.reconnected_elsewhere();
    };
    let (made, ()) = tokio::join!(creating, bring_back);
    made.expect("the new file is made once the share is back");
    assert_eq!(size_of(&inner, app_path!("/docs/new.txt")).await, Some(0));
}

/// The queue row's Cancel reaches an instant op's wait: the rename ends at
/// once as cancelled, and nothing moved.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancelling_a_managed_rename_while_it_waits_ends_it_at_once() {
    let engine = TestOperations::new();
    let (inner, share) = registered_share(&engine, "instant-managed-cancel").await;
    share.drop_at_rename(0, RenameDrop::BeforeTheServerSeesIt);

    let renaming = engine.rename_managed(
        app_path!("/docs/a.txt").to_owned(),
        crate::testing::rename_target(app_path!("/docs/c.txt")),
        false,
        "instant-managed-cancel".to_owned(),
        Initiator::User,
    );
    let cancel = async {
        let id = waiting_instant_op(&engine).await;
        engine.cancel_write_operation(&id, false);
    };
    let (renamed, ()) = tokio::time::timeout(WAIT, async { tokio::join!(renaming, cancel) })
        .await
        .expect("a cancel ends the wait at once, not after the 15-minute budget");

    let error = renamed.expect_err("a cancelled rename didn't happen");
    assert!(
        matches!(
            &error,
            MutationError::Volume {
                error: VolumeError::Cancelled(_)
            }
        ),
        "the cancel is the answer: {error:?}"
    );
    assert!(inner.exists(app_path!("/docs/a.txt")).await, "nothing moved");
    assert!(
        engine.manager().list().is_empty(),
        "the instant op's record went with it"
    );
}

/// A NAS that stays silent while it reads connected: the rename keeps saying it
/// waits, also while it's asked again (that hung ask is most of the wait, and the
/// dialog offers Cancel only while it's said), and a Cancel ends it in seconds.
#[tokio::test(start_paused = true)]
async fn a_rename_on_a_silent_server_says_it_waits_and_cancels_at_any_moment() {
    let engine = TestOperations::new();
    let inner = InMemoryVolume::new("Testnas");
    inner.create_file(app_path!("/a.txt"), b"aaa").await.unwrap();
    let nas = SilentServer::new(BackendKind::Smb, "instant-silent", inner);
    nas.fall_silent_for(24 * 60 * 60 * SECOND);
    let op = engine.register_state(
        "instant-silent",
        Arc::new(engine.new_operation_state(Duration::from_millis(50))),
    );
    let volume: Arc<dyn Volume> = Arc::clone(&nas) as Arc<dyn Volume>;
    let renaming = rename_riding_out_drops(
        op.state(),
        None,
        &volume,
        app_path!("/a.txt"),
        app_path!("/b.txt"),
        false,
    );
    let cancel = async {
        while op.state().outage.waiting_for().is_none() {
            pass(Duration::from_millis(10)).await;
        }
        for second in 0..200 {
            assert_eq!(
                op.state().outage.waiting_for().as_deref(),
                Some("Testnas"),
                "second {second}"
            );
            pass(SECOND).await;
        }
        engine.cancel_write_operation(op.id(), false);
        tokio::time::Instant::now()
    };

    let (renamed, cancelled_at) = tokio::join!(renaming, cancel);

    assert!(matches!(renamed, Err(VolumeError::Cancelled(_))), "{renamed:?}");
    let took = cancelled_at.elapsed();
    assert!(took <= 6 * SECOND, "the cancel took {took:?}");
    assert!(nas.inner.exists(app_path!("/a.txt")).await, "nothing moved");
    assert_eq!(op.state().outage.waiting_for(), None);
}

/// An engine whose operations report to `sink`, as the app's do.
fn engine_reporting_to(sink: &Arc<crate::testing::CollectorEventSink>) -> TestOperations {
    let sink = Arc::clone(sink);
    TestOperations::with(move |builder| {
        builder.operation_sinks(Box::new(move || Arc::clone(&sink) as Arc<dyn OperationEventSink>))
    })
}

/// An instant op has no transfer probe to speak for it, so its wait goes out
/// on `write-progress` under the id its caller named: the queue row and the
/// new-entry dialog read "Waiting for Testnas to come back" from it. Once the
/// share is back, a second event says the wait is over.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_waiting_managed_create_says_what_it_waits_for_under_the_id_it_was_named() {
    use crate::types::{TransferWaitReason, WriteOperationPhase, WriteOperationType};

    let sink = Arc::new(crate::testing::CollectorEventSink::new());
    let engine = engine_reporting_to(&sink);
    let (inner, share) = registered_share(&engine, "instant-announce").await;
    share.drop_at_create_of(Path::new("/docs/new"), RenameDrop::BeforeTheServerSeesIt);
    let named = cmdr_operation_log::new_operation_id();

    let creating = engine.create_directory_managed_as(
        named.clone(),
        Some("instant-announce".to_owned()),
        app_path!("/docs").to_owned(),
        "new".to_owned(),
        Initiator::User,
    );
    let bring_back = async {
        assert_eq!(
            waiting_instant_op(&engine).await,
            named,
            "the op runs under the id it was named"
        );
        wait_until_async(WAIT, "the wait to be announced", || {
            !sink.progress.lock().expect("progress").is_empty()
        })
        .await;
        share.reconnected_elsewhere();
    };
    let (made, ()) = tokio::join!(creating, bring_back);
    made.expect("the new folder is made once the share is back");
    assert!(inner.is_directory(app_path!("/docs/new")).await.unwrap());

    let progress = sink.progress.lock().expect("progress").clone();
    let waiting = progress.first().expect("the wait went out");
    assert_eq!(waiting.operation_id, named.as_str());
    assert_eq!(waiting.operation_type, WriteOperationType::CreateFolder);
    assert_eq!(
        waiting.phase,
        WriteOperationPhase::InstantChange,
        "an instant op never scans"
    );
    let activity = waiting.activity.as_ref().expect("the wait names itself");
    assert_eq!(activity.waiting_on, TransferWaitReason::Reconnecting);
    assert_eq!(activity.reconnecting_volume.as_deref(), Some("Testnas"));
    let over = progress.last().expect("and its end");
    assert!(progress.len() >= 2, "the end of the wait goes out too: {progress:?}");
    assert_eq!(over.activity, None, "once back, nothing is waited on");
}

/// The same for a rename, through `rename_managed_as`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_waiting_managed_rename_says_what_it_waits_for() {
    use crate::types::{TransferWaitReason, WriteOperationType};

    let sink = Arc::new(crate::testing::CollectorEventSink::new());
    let engine = engine_reporting_to(&sink);
    let (_inner, share) = registered_share(&engine, "instant-announce-rename").await;
    share.drop_at_rename(0, RenameDrop::BeforeTheServerSeesIt);
    let named = cmdr_operation_log::new_operation_id();

    let renaming = engine.rename_managed_as(
        named.clone(),
        app_path!("/docs/a.txt").to_owned(),
        crate::testing::rename_target(app_path!("/docs/c.txt")),
        false,
        "instant-announce-rename".to_owned(),
        Initiator::User,
    );
    let bring_back = async {
        waiting_instant_op(&engine).await;
        wait_until_async(WAIT, "the wait to be announced", || {
            !sink.progress.lock().expect("progress").is_empty()
        })
        .await;
        share.reconnected_elsewhere();
    };
    let (renamed, ()) = tokio::join!(renaming, bring_back);
    renamed.expect("the rename lands once the share is back");

    let progress = sink.progress.lock().expect("progress").clone();
    let waiting = progress.first().expect("the wait went out");
    assert_eq!(waiting.operation_id, named.as_str());
    assert_eq!(waiting.operation_type, WriteOperationType::Rename);
    assert_eq!(
        waiting.activity.as_ref().map(|activity| activity.waiting_on),
        Some(TransferWaitReason::Reconnecting)
    );
}
