//! [`OutageVolume::forwarding`] answers as its inner volume does, `wrap` keeps
//! the SMB shape, and an outage still drops and comes back over a backend that
//! isn't SMB-shaped.

use cmdr_operation_log::types::OperationId;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::app_path;
use cmdr_fs::app_path::AppPath;
use cmdr_fs::testing::wait_until_async;
use cmdr_fs::volume::{BackendKind, ConnectionState, InMemoryVolume, Presence, Volume};

use crate::event_sinks::CollectorEventSink;
use crate::outage_slot::OutagePolicy;
use crate::state::WriteOperationState;
use crate::testing::TestOperations;
use crate::transfer::capability_answers_test_support::answers_of;
use crate::transfer::outage_volume_test_support::{ForwardingOutageVolume, OutageVolume};
use crate::transfer::volume::copy_volumes_with_progress;
use crate::types::{ConflictResolution, VolumeCopyConfig};

/// An inner double with every server and transport knob on.
fn every_knob() -> InMemoryVolume {
    InMemoryVolume::new("test_share_1")
        .with_atomic_replace_rename()
        .with_copy_within()
        .with_single_shot_writes()
        .with_remote_window(2)
        .with_whole_publish()
        .with_cut_off_writes_landing_late()
        .with_continuable_writes()
        .with_renames_by_copy()
        .with_sibling_duplicates_allowed()
        .with_composed_new_names()
        .with_unknown_length_writes()
        .with_links()
        .with_backend_kind(BackendKind::Webdav)
}

async fn assert_forwarding_answers_as(inner: InMemoryVolume) {
    let inner = Arc::new(inner);
    let outage = OutageVolume::forwarding(Arc::clone(&inner), "test-forwarding-answers");
    assert_eq!(answers_of(outage.as_ref()).await, answers_of(inner.as_ref()).await);
}

#[tokio::test]
async fn forwarding_answers_every_capability_as_an_inner_with_every_knob_does() {
    assert_forwarding_answers_as(every_knob()).await;
}

#[tokio::test]
async fn forwarding_answers_every_capability_as_a_plain_inner_does() {
    assert_forwarding_answers_as(InMemoryVolume::new("test_share_1")).await;
}

/// The control: `wrap` keeps answering as the SMB share it stands in for,
/// whatever its inner double's knobs say.
#[tokio::test]
async fn wrap_keeps_the_smb_shape_over_an_inner_with_every_knob() {
    let outage = OutageVolume::wrap(Arc::new(every_knob()), "test-wrap-shape");
    let answers = answers_of(outage.as_ref()).await;
    assert!(!answers.atomic_replace_rename);
    assert!(!answers.copy_within);
    assert!(!answers.single_shot);
    assert!(!answers.operations_are_local);
    assert!(!answers.publishes_writes_whole);
    assert!(!answers.continues_writes);
    assert_eq!(answers.backend_kind, BackendKind::Smb);
    assert!(answers.streaming);
}

/// One SMB arming call, by its name.
type SmbArming = (&'static str, fn(&OutageVolume));

#[test]
fn forwarding_refuses_the_smb_arming_calls() {
    let outage = OutageVolume::forwarding(Arc::new(InMemoryVolume::new("test_share_1")), "test-forwarding-arms");
    let arms: [SmbArming; 4] = [
        ("replace_atomically", |outage| outage.replace_atomically()),
        ("publish_whole", |outage| outage.publish_whole()),
        ("copy_on_the_server", |outage| outage.copy_on_the_server()),
        ("serve_as", |outage| outage.serve_as(BackendKind::Adb)),
    ];
    for (knob, arm) in arms {
        let refused = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| arm(&outage)));
        assert!(refused.is_err(), "`{knob}` must refuse on a forwarding outage");
    }
}

#[tokio::test]
async fn a_down_session_refuses_the_gated_calls_and_reads_as_disconnected() {
    let inner = Arc::new(InMemoryVolume::new("test_share_1").with_renames_by_copy());
    let outage = OutageVolume::forwarding(inner, "test-forwarding-down");
    outage.go_away();
    assert_eq!(outage.connection_state(), Some(ConnectionState::Disconnected));
    assert!(
        outage.rename_work(app_path!("/")).await.is_err(),
        "a gated call meets the session"
    );
    assert_ne!(outage.presence(app_path!("/")).await, Presence::Present);
    assert!(
        outage.list_directory(app_path!("/"), None).await.is_err(),
        "the outage's own calls refuse too"
    );
}

const WAIT: Duration = Duration::from_secs(10);
const CADENCE: &[Duration] = &[Duration::from_millis(10), Duration::from_millis(20)];

/// An S3-shaped share: whole-publish writes, renames by copy, composed names,
/// a remote window.
fn s3_shaped() -> InMemoryVolume {
    InMemoryVolume::new("test_bucket_1")
        .with_space_info(10_000_000, 10_000_000)
        .with_backend_kind(BackendKind::S3)
        .with_whole_publish()
        .with_renames_by_copy()
        .with_composed_new_names()
        .with_remote_window(4)
}

/// A session blip over a backend `wrap` can't play: the copy waits, the
/// session comes back on the first reconnect, and every file lands.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_blip_over_an_s3_shaped_inner_reconnects_and_every_file_lands() {
    let engine = TestOperations::new();
    let source = Arc::new(InMemoryVolume::new("Source").with_space_info(10_000_000, 10_000_000));
    source.create_directory(app_path!("/album")).await.unwrap();
    for n in 0..4 {
        let path = format!("/album/f{n}.bin");
        source
            .create_file(
                AppPath::from_normalized(&path).expect("a canonical path"),
                format!("file {n}").as_bytes(),
            )
            .await
            .unwrap();
    }
    let inner = Arc::new(s3_shaped());
    let bucket = OutageVolume::forwarding(Arc::clone(&inner), "test-forwarding-blip");
    assert!(
        bucket.publishes_writes_whole(),
        "the bucket answers as the S3-shaped inner"
    );
    bucket.drop_at_write(1);
    let state = Arc::new(
        engine
            .new_operation_state(Duration::from_millis(50))
            .with_outage_policy(OutagePolicy {
                budget: Duration::from_secs(30),
                cadence: CADENCE,
                poll_every: Duration::from_millis(5),
                attempt_timeout: Duration::from_secs(1),
            }),
    );
    let op = engine.register_state("test-forwarding-blip", Arc::clone(&state));
    come_back_when_waited_for(&state, &bucket);

    copy_volumes_with_progress(
        Arc::new(CollectorEventSink::new()),
        op.id(),
        &state,
        source as Arc<dyn Volume>,
        &crate::testing::app_paths_of(&[PathBuf::from("/album")]),
        Arc::clone(&bucket) as Arc<dyn Volume>,
        &crate::testing::app_path_of(Path::new("/")),
        &VolumeCopyConfig {
            conflict_resolution: ConflictResolution::Overwrite,
            progress_interval_ms: 0,
            ..VolumeCopyConfig::default()
        },
    )
    .await
    .expect("a bucket that comes back within the budget must not fail the copy");

    assert!(bucket.reconnect_attempts() >= 1, "the copy reconnected the session");
    assert_eq!(bucket.connection_state(), Some(ConnectionState::Direct));
    for n in 0..4 {
        let path = format!("/album/f{n}.bin");
        assert!(
            inner
                .exists(AppPath::from_normalized(&path).expect("a canonical path"))
                .await,
            "{path} landed"
        );
    }
}

/// Brings the session back once the operation has started waiting for it.
fn come_back_when_waited_for(state: &Arc<WriteOperationState>, outage: &Arc<ForwardingOutageVolume>) {
    let state = Arc::clone(state);
    let outage = Arc::clone(outage);
    tokio::spawn(async move {
        wait_until_async(WAIT, "the copy to wait for the session", || {
            state.outage.waiting_for().is_some()
        })
        .await;
        outage.become_reachable();
    });
}

/// A copy within one forwarding share runs on the inner's server, through the
/// session gate, and the wrapper's count reads the inner's.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_copy_within_a_forwarding_share_runs_on_its_server() {
    let inner = Arc::new(InMemoryVolume::new("test_share_1").with_copy_within());
    inner.create_file(app_path!("/notes.txt"), b"some notes").await.unwrap();
    inner.create_directory(app_path!("/backup")).await.unwrap();
    let share = OutageVolume::forwarding(Arc::clone(&inner), "test-forwarding-server-copy");
    let engine = TestOperations::new();

    copy_volumes_with_progress(
        Arc::new(CollectorEventSink::new()),
        &OperationId::from_wire("test-forwarding-server-copy"),
        &Arc::new(engine.new_operation_state(Duration::ZERO)),
        Arc::clone(&share) as Arc<dyn Volume>,
        &[app_path!("/notes.txt").to_owned()],
        Arc::clone(&share) as Arc<dyn Volume>,
        app_path!("/backup"),
        &VolumeCopyConfig::default(),
    )
    .await
    .expect("the copy lands");

    assert_eq!(share.server_copies(), 1, "the inner's server made the copy");
    assert!(inner.exists(app_path!("/backup/notes.txt")).await);
}
