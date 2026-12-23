//! A mirror that swaps a folder for a file and a file for a folder, on a live server (#2350),
//! written once for every network backend: finished, and stopped partway. The unit cells play the
//! servers (`crates/cmdr-operations/src/synchronize/replacement_moment_tests.rs`); these show that a
//! real one renames, copies, and refuses the way those doubles do.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::volume::Volume;
use cmdr_operation_log::types::{Initiator, OperationId};
use cmdr_operations::testing::{CollectorEventSink, TestOperations};
use cmdr_operations::{
    SourceFingerprint, SyncDeleteHow, SyncRun, SyncSide, SyncStarted, SyncStep, TargetExpectation, WriteOperationPhase,
};

use super::super::network_gated_source_test_support::gated_reads;
use super::super::network_semantics_test_support::{local_volume, names_in, seed, try_read};
use super::super::network_transfer_test_support::{budget, clean_deep, place_on, self_describing_bytes};

const SETTLE_BUDGET: Duration = Duration::from_secs(25);

/// Several of the local disk's read chunks, so the gate holds the file partway.
const NEW_FILE_BYTES: usize = 8 * 1024 * 1024;

/// A mirror from the left onto `dir` on `remote`, its steps added one by one as a plan names them.
struct Mirror {
    engine: TestOperations,
    left: Arc<dyn Volume>,
    left_root: PathBuf,
    remote: Arc<dyn Volume>,
    dir: PathBuf,
    steps: Vec<SyncStep>,
}

impl Mirror {
    fn new(left: Arc<dyn Volume>, left_root: PathBuf, remote: Arc<dyn Volume>, dir: PathBuf) -> Self {
        let engine = TestOperations::new();
        engine.volumes().register("left", Arc::clone(&left));
        engine.volumes().register("right", Arc::clone(&remote));
        Self {
            engine,
            left,
            left_root,
            remote,
            dir,
            steps: Vec::new(),
        }
    }

    /// Removes `rel` for good on the right, for the replacement of `unit` when it names one.
    async fn delete(&mut self, rel: &str, unit: Option<&str>) {
        let path = place_on(&*self.remote, &self.dir.join(rel));
        self.steps.push(SyncStep::Delete {
            side: SyncSide::Right,
            rel_path: rel.into(),
            how: SyncDeleteHow::Permanent,
            target: TargetExpectation::read(&*self.remote, &path).await.expect("a fixture"),
            size_hint: None,
            replacement: unit.map(str::to_string),
        });
    }

    /// Copies `rel` from the left into the place it replaces.
    async fn replace(&mut self, rel: &str) {
        let path = place_on(&*self.left, &self.left_root.join(rel));
        self.steps.push(SyncStep::Copy {
            from: SyncSide::Left,
            rel_path: rel.into(),
            landing_rel_path: None,
            overwrite: false,
            source: SourceFingerprint::read_on(&*self.left, &path).await.expect("a fixture"),
            target: TargetExpectation::Absent,
            size_hint: None,
            replacement: Some(rel.into()),
        });
    }

    async fn start(&mut self) -> (Arc<CollectorEventSink>, SyncStarted) {
        let events = Arc::new(CollectorEventSink::new());
        let run = SyncRun {
            left_volume_id: "left".into(),
            left_root: place_on(&*self.left, &self.left_root),
            right_volume_id: "right".into(),
            right_root: place_on(&*self.remote, &self.dir),
            steps: std::mem::take(&mut self.steps),
            progress_interval_ms: 0,
            space_shortfall: Default::default(),
        };
        let started = self
            .engine
            .start_sync(Arc::clone(&events) as _, run, Initiator::User)
            .await;
        (events, started.expect("the mirror starts"))
    }
}

async fn settled(events: &CollectorEventSink) {
    crate::test_support::wait_until_async(budget(SETTLE_BUDGET), "the mirror to settle", || {
        !events.settled.lock_ignore_poison().is_empty()
    })
    .await;
}

/// Both ways round in one run: each new entry is there, whole, and nothing of the old ones.
pub(in super::super) async fn a_mirror_swaps_a_folder_and_a_file(remote: Arc<dyn Volume>, dir: PathBuf) {
    let old: &[(&str, &[u8])] = &[
        ("photos/one.jpg", b"old one"),
        ("photos/deep/two.jpg", b"old two"),
        ("notes", b"the old notes"),
    ];
    seed(&*remote, &dir, old).await;
    let (_dir, left) = local_volume("mirror-swaps");
    let new: &[(&str, &[u8])] = &[
        ("photos", b"the new file"),
        ("notes/a.txt", b"a"),
        ("notes/deep/b.txt", b"b"),
    ];
    seed(&*left, Path::new(""), new).await;
    let mut mirror = Mirror::new(left, PathBuf::new(), Arc::clone(&remote), dir.clone());
    for rel in ["photos/deep/two.jpg", "photos/one.jpg", "photos/deep", "photos"] {
        mirror.delete(rel, Some("photos")).await;
    }
    mirror.replace("photos").await;
    mirror.delete("notes", Some("notes")).await;
    mirror.replace("notes").await;

    let (events, _) = mirror.start().await;
    settled(&events).await;

    let errors = events.errors.lock_ignore_poison().clone();
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(names_in(&*remote, &dir).await, ["notes", "photos"]);
    for (rel, bytes) in new {
        assert_eq!(
            try_read(&*remote, &dir.join(rel)).await.as_deref(),
            Some(*bytes),
            "{rel}"
        );
    }
    assert_eq!(events.complete.lock_ignore_poison()[0].kept_aside, []);

    clean_deep(&*remote, &dir).await;
}

/// A Cancel while the new file is on its way: the old folder is back, whole, and nothing else is
/// there. A server that moves a folder file by file counts them.
pub(in super::super) async fn a_cancelled_mirror_brings_the_old_folder_back(remote: Arc<dyn Volume>, dir: PathBuf) {
    const PLACE: &str = "photos";
    let old: Vec<(String, Vec<u8>)> = (0..12)
        .map(|n| (format!("{PLACE}/{}/{n}.jpg", n % 3), format!("old {n}").into_bytes()))
        .collect();
    let seeds: Vec<(&str, &[u8])> = old
        .iter()
        .map(|(rel, bytes)| (rel.as_str(), bytes.as_slice()))
        .collect();
    seed(&*remote, &dir, &seeds).await;
    let (_dir, left) = local_volume("mirror-cancelled");
    let new = self_describing_bytes(NEW_FILE_BYTES, "cancelled");
    seed(&*left, Path::new(""), &[(PLACE, new.as_slice())]).await;
    let source = gated_reads(left);
    let mut mirror = Mirror::new(
        Arc::clone(&source.volume),
        PathBuf::new(),
        Arc::clone(&remote),
        dir.clone(),
    );
    for (rel, _) in &old {
        mirror.delete(rel, Some(PLACE)).await;
    }
    for folder in 0..3 {
        mirror.delete(&format!("{PLACE}/{folder}"), Some(PLACE)).await;
    }
    mirror.delete(PLACE, Some(PLACE)).await;
    mirror.replace(PLACE).await;
    let (events, started) = mirror.start().await;
    source.gate.add_permits(1);
    crate::test_support::wait_until_async(budget(SETTLE_BUDGET), "the new file to be on its way", || {
        source.handed_out.load(std::sync::atomic::Ordering::SeqCst) >= 1
    })
    .await;

    let id = OperationId::from_wire(started.operation_id);
    mirror.engine.cancel_write_operation(&id, false);
    source.gate.add_permits(1_000);
    settled(&events).await;

    let cancelled = events.cancelled.lock_ignore_poison().clone();
    assert_eq!(cancelled.len(), 1, "{:?}", events.errors.lock_ignore_poison());
    assert_eq!(cancelled[0].rollback.recovered, []);
    assert_eq!(names_in(&*remote, &dir).await, [PLACE]);
    for (rel, bytes) in &old {
        let there = try_read(&*remote, &dir.join(rel)).await;
        assert_eq!(there.as_deref(), Some(bytes.as_slice()), "{rel}");
    }
    let progress = events.progress.lock_ignore_poison().clone();
    let back: Vec<usize> = progress
        .iter()
        .filter(|frame| frame.phase == WriteOperationPhase::RollingBack)
        .map(|frame| frame.files_done)
        .collect();
    let counted: Vec<usize> = if remote.renames_can_copy() {
        (0..=12).collect()
    } else {
        Vec::new()
    };
    assert_eq!(back, counted);

    clean_deep(&*remote, &dir).await;
}
