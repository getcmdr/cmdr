//! The target binding: what an expectation holds to, and the gate both conflict
//! resolvers ask right before a clash writes.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::volume::{InMemoryVolume, Volume};
use cmdr_operation_log::types::SkipReason;

use super::{ExpectedTargets, TargetExpectation};
use crate::event_sinks::CollectorEventSink;
use crate::testing::{TestOperations, app_path_of, app_paths_of};
use crate::types::{ConflictResolution, SourceItemOutcome, VolumeCopyConfig};
use cmdr_fs::ignore_poison::IgnorePoison;

fn file(size: u64, modified: i64) -> TargetExpectation {
    TargetExpectation::File {
        size: Some(size),
        modified: Some(modified),
    }
}

#[test]
fn an_expectation_holds_only_to_what_it_names() {
    assert!(TargetExpectation::Absent.is_met_by(&TargetExpectation::Absent));
    assert!(TargetExpectation::Directory.is_met_by(&TargetExpectation::Directory));
    assert!(file(3, 100).is_met_by(&file(3, 100)));
    assert!(!file(3, 100).is_met_by(&file(4, 100)), "a size change");
    assert!(!file(3, 100).is_met_by(&file(3, 101)), "a time change");
    assert!(
        !file(3, 100).is_met_by(&TargetExpectation::Directory),
        "a file became a folder"
    );
    assert!(
        !TargetExpectation::Directory.is_met_by(&file(3, 100)),
        "a folder became a file"
    );
    assert!(
        !TargetExpectation::Absent.is_met_by(&file(3, 100)),
        "something appeared"
    );
    // A field the expectation leaves out isn't compared (MTP has no times) ...
    let no_time = TargetExpectation::File {
        size: Some(3),
        modified: None,
    };
    assert!(no_time.is_met_by(&file(3, 999)));
    // ... and one it names that the live entry can't answer is a mismatch.
    let live_without_time = TargetExpectation::File {
        size: Some(3),
        modified: None,
    };
    assert!(!file(3, 100).is_met_by(&live_without_time));
}

/// Where the fixture's copy lands.
fn landing() -> cmdr_fs::app_path::AppPathBuf {
    app_path_of(Path::new("/dst/a.txt"))
}

fn in_memory(name: &str) -> Arc<InMemoryVolume> {
    Arc::new(InMemoryVolume::new(name).with_space_info(1_000_000, 900_000))
}

async fn copy_bound(
    engine: &TestOperations,
    targets: ExpectedTargets,
    source: &Arc<InMemoryVolume>,
    dest: &Arc<InMemoryVolume>,
    policy: ConflictResolution,
) -> Arc<CollectorEventSink> {
    let state =
        Arc::new(crate::testing::new_operation_state(engine, Duration::ZERO).with_expected_targets(Arc::new(targets)));
    let events = Arc::new(CollectorEventSink::new());
    crate::copy_volumes_with_progress(
        Arc::clone(&events) as _,
        "op-target-binding",
        &state,
        Arc::clone(source) as Arc<dyn Volume>,
        &app_paths_of([PathBuf::from("/src/a.txt")]),
        Arc::clone(dest) as Arc<dyn Volume>,
        &app_path_of(Path::new("/dst")),
        &VolumeCopyConfig {
            conflict_resolution: policy,
            ..VolumeCopyConfig::default()
        },
    )
    .await
    .expect("the copy runs");
    events
}

async fn read(volume: &InMemoryVolume, path: &cmdr_fs::app_path::AppPath) -> Vec<u8> {
    let mut stream = volume.open_read_stream(path).await.expect("open");
    let mut bytes = Vec::new();
    while let Some(chunk) = stream.next_chunk().await {
        bytes.extend(chunk.expect("read"));
    }
    bytes
}

async fn fixture() -> (TestOperations, Arc<InMemoryVolume>, Arc<InMemoryVolume>) {
    let engine = TestOperations::new();
    let source = in_memory("Src");
    let dest = in_memory("Dst");
    source
        .create_directory_all(&app_path_of(Path::new("/src")))
        .await
        .expect("src");
    source
        .create_file(&app_path_of(Path::new("/src/a.txt")), b"new bytes")
        .await
        .expect("source");
    dest.create_directory_all(&app_path_of(Path::new("/dst")))
        .await
        .expect("dst");
    dest.create_file(&app_path_of(Path::new("/dst/a.txt")), b"old")
        .await
        .expect("dest");
    (engine, source, dest)
}

/// Inside the cross-volume resolver: an Absent expectation skips a clash even
/// under a configured Overwrite, and says why.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_volume_resolver_skips_a_clash_where_nothing_was_expected() {
    let (engine, source, dest) = fixture().await;
    let targets = ExpectedTargets::new([(landing(), TargetExpectation::Absent)]);

    let events = copy_bound(&engine, targets, &source, &dest, ConflictResolution::Overwrite).await;

    assert_eq!(read(&dest, &landing()).await, b"old", "the file nobody reviewed stays");
    let items = events.source_items_done.lock_ignore_poison().clone();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].outcome, SourceItemOutcome::Skipped);
    assert_eq!(items[0].skip_reason, Some(SkipReason::TargetChanged));
    let complete = events.complete.lock_ignore_poison()[0].clone();
    let said: Vec<_> = complete.skip_reasons.iter().map(|r| (r.reason, r.count)).collect();
    assert_eq!(
        said,
        [(SkipReason::TargetChanged, 1)],
        "❌ not a file that was there already"
    );
}

/// Inside the cross-volume resolver: a landing that still is what was reviewed
/// is overwritten, and one that changed since is left alone.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_volume_resolver_overwrites_only_the_file_that_was_reviewed() {
    let (engine, source, dest) = fixture().await;
    let reviewed = TargetExpectation::read(&*dest, &app_path_of(Path::new("/dst/a.txt")))
        .await
        .expect("readable");
    let targets = ExpectedTargets::new([(landing(), reviewed.clone())]);
    copy_bound(&engine, targets, &source, &dest, ConflictResolution::Overwrite).await;
    assert_eq!(
        read(&dest, &landing()).await,
        b"new bytes",
        "the reviewed file is replaced"
    );

    let (engine, source, dest) = fixture().await;
    dest.delete(&app_path_of(Path::new("/dst/a.txt")))
        .await
        .expect("replaced");
    dest.create_file(&app_path_of(Path::new("/dst/a.txt")), b"edited since review")
        .await
        .expect("an edit");
    let targets = Arc::new(ExpectedTargets::new([(landing(), reviewed)]));
    let state = Arc::new(
        crate::testing::new_operation_state(&engine, Duration::ZERO).with_expected_targets(Arc::clone(&targets)),
    );
    crate::copy_volumes_with_progress(
        Arc::new(CollectorEventSink::new()),
        "op-target-binding",
        &state,
        Arc::clone(&source) as Arc<dyn Volume>,
        &app_paths_of([PathBuf::from("/src/a.txt")]),
        Arc::clone(&dest) as Arc<dyn Volume>,
        &app_path_of(Path::new("/dst")),
        &VolumeCopyConfig {
            conflict_resolution: ConflictResolution::Overwrite,
            ..VolumeCopyConfig::default()
        },
    )
    .await
    .expect("the copy runs");
    assert_eq!(read(&dest, &landing()).await, b"edited since review");
    assert_eq!(targets.skip_reason_for(&landing()), Some(SkipReason::TargetChanged));
}
