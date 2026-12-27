//! A two-folder rig for the synchronize run's cells: two volumes, a root on
//! each, fixtures, and the plan's steps captured the way the app captures them.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::app_path::{AppName, AppPathBuf, PathArithmetic, RelativeAppPath};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::{TestDir, test_volume_id, wait_until_async};
use cmdr_fs::volume::{InMemoryVolume, Volume, root_volume_id};
use cmdr_operation_log::types::{Initiator, SkipReason};

use super::{SyncDeleteHow, SyncRun, SyncSide, SyncStarted, SyncStep};
use crate::event_sinks::CollectorEventSink;
use crate::source_binding::SourceFingerprint;
use crate::target_binding::TargetExpectation;
use crate::testing::{TestOperationLog, TestOperations, app_path_of};
use crate::types::{SourceItemOutcome, SpaceShortfall};

pub(super) const WAIT: Duration = Duration::from_secs(10);

/// Two folders on two volumes, on an engine journaling into its own log.
pub(super) struct Rig {
    pub(super) engine: TestOperations,
    pub(super) log: Arc<TestOperationLog>,
    pub(super) left: Arc<dyn Volume>,
    pub(super) right: Arc<dyn Volume>,
    pub(super) left_id: &'static str,
    pub(super) right_id: &'static str,
    pub(super) left_root: AppPathBuf,
    pub(super) right_root: AppPathBuf,
    _tmp: TestDir,
}

/// An in-memory volume on a lane of its own.
pub(super) fn in_memory(name: &str) -> InMemoryVolume {
    InMemoryVolume::new(name)
        .with_space_info(10_000_000, 9_000_000)
        .with_lane_key(name)
}

impl Rig {
    /// Two in-memory volumes (`/L` on `left`, `/R` on `right`).
    pub(super) async fn mem_mem() -> Self {
        Self::with(in_memory("Left"), in_memory("Right")).await
    }

    /// Two in-memory volumes built by the caller.
    pub(super) async fn with(left: InMemoryVolume, right: InMemoryVolume) -> Self {
        Self::with_log(left, right, Arc::new(TestOperationLog::opened("synchronize"))).await
    }

    /// [`Self::with`], journaling into `log`: a cell with many runs shares one, since each is a
    /// database of its own.
    pub(super) async fn with_log(left: InMemoryVolume, right: InMemoryVolume, log: Arc<TestOperationLog>) -> Self {
        let engine = TestOperations::journaling_into(&log);
        let left: Arc<dyn Volume> = Arc::new(left);
        let right: Arc<dyn Volume> = Arc::new(right);
        engine.volumes().register(&test_volume_id("left"), Arc::clone(&left));
        engine.volumes().register(&test_volume_id("right"), Arc::clone(&right));
        let rig = Self {
            engine,
            log,
            left,
            right,
            left_id: "left",
            right_id: "right",
            left_root: app_path_of(Path::new("/L")),
            right_root: app_path_of(Path::new("/R")),
            _tmp: TestDir::new("synchronize_mem"),
        };
        rig.mkdir(SyncSide::Left, "").await;
        rig.mkdir(SyncSide::Right, "").await;
        rig
    }

    /// The local disk (a scratch folder under `root`) on the left, an in-memory
    /// volume on the right: two different volume kinds.
    pub(super) async fn local_mem() -> Self {
        Self::local_mem_with(in_memory("Right")).await
    }

    /// [`Self::local_mem`] with the right volume built by the caller.
    pub(super) async fn local_mem_with(right: InMemoryVolume) -> Self {
        let log = Arc::new(TestOperationLog::opened("synchronize-local"));
        let engine = TestOperations::journaling_into(&log);
        let tmp = TestDir::new("synchronize_local");
        let left = crate::host::testing::scratch_disk_root();
        let right: Arc<dyn Volume> = Arc::new(right);
        engine.volumes().register(&root_volume_id(), Arc::clone(&left));
        engine.volumes().register(&test_volume_id("right"), Arc::clone(&right));
        let left_root = app_path_of(&tmp.join("L"));
        let rig = Self {
            engine,
            log,
            left,
            right,
            left_id: "root",
            right_id: "right",
            left_root,
            right_root: app_path_of(Path::new("/R")),
            _tmp: tmp,
        };
        rig.mkdir(SyncSide::Left, "").await;
        rig.mkdir(SyncSide::Right, "").await;
        rig
    }

    pub(super) fn volume(&self, side: SyncSide) -> &Arc<dyn Volume> {
        match side {
            SyncSide::Left => &self.left,
            SyncSide::Right => &self.right,
        }
    }

    /// `rel` under `side`'s root (`""` is the root).
    pub(super) fn path(&self, side: SyncSide, rel: &str) -> AppPathBuf {
        let root = match side {
            SyncSide::Left => &self.left_root,
            SyncSide::Right => &self.right_root,
        };
        if rel.is_empty() {
            return root.clone();
        }
        root.join_relative(RelativeAppPath::new(rel).expect("plain names"))
            .expect("joins")
    }

    /// `rel` on `side` as a `std::path` value (`testing::std_view`: its plain native spelling, else
    /// its wire text, as an in-memory side's POSIX path reads on every host).
    pub(super) fn native(&self, side: SyncSide, rel: &str) -> PathBuf {
        crate::testing::std_view(&self.path(side, rel))
    }

    pub(super) async fn mkdir(&self, side: SyncSide, rel: &str) {
        self.volume(side)
            .create_directory_all(&self.path(side, rel))
            .await
            .expect("a folder");
    }

    /// A file at `rel` on `side`, its parents made.
    pub(super) async fn file(&self, side: SyncSide, rel: &str, bytes: &[u8]) {
        let path = self.path(side, rel);
        if let Some((parent, _)) = rel.rsplit_once('/') {
            self.mkdir(side, parent).await;
        }
        // Replacing an existing fixture takes it away first, so every volume ends
        // with the new bytes.
        let _ = self.volume(side).delete(&path).await;
        self.volume(side)
            .create_file(&path, bytes)
            .await
            .expect("a fixture file");
    }

    /// The bytes of the file at `rel` on `side`, or `None` when there's none.
    pub(super) async fn read(&self, side: SyncSide, rel: &str) -> Option<Vec<u8>> {
        let mut stream = self.volume(side).open_read_stream(&self.path(side, rel)).await.ok()?;
        let mut bytes = Vec::new();
        while let Some(chunk) = stream.next_chunk().await {
            bytes.extend(chunk.ok()?);
        }
        Some(bytes)
    }

    /// What is at `rel` on `side` now.
    pub(super) async fn expect(&self, side: SyncSide, rel: &str) -> TargetExpectation {
        TargetExpectation::read(&**self.volume(side), &self.path(side, rel))
            .await
            .expect("readable")
    }

    /// The fingerprint the app takes of a source: local when its volume has a
    /// `local_path()`, remote when not.
    pub(super) async fn fingerprint(&self, side: SyncSide, rel: &str) -> SourceFingerprint {
        let native = self.native(side, rel);
        let volume = self.volume(side);
        match volume.local_path() {
            Some(_) => SourceFingerprint::read_local(&native).expect("a local source"),
            None => SourceFingerprint::read_remote(&**volume, &self.path(side, rel))
                .await
                .expect("a remote source"),
        }
    }

    /// A copy step from `from`, captured now (the plan's moment).
    pub(super) async fn copy(&self, from: SyncSide, rel: &str, overwrite: bool) -> SyncStep {
        SyncStep::Copy {
            from,
            rel_path: rel.to_string(),
            landing_rel_path: None,
            overwrite,
            source: self.fingerprint(from, rel).await,
            target: self.expect(from.other(), rel).await,
            size_hint: None,
            replacement: None,
        }
    }

    /// A delete step on `side`, captured now.
    pub(super) async fn delete(&self, side: SyncSide, rel: &str, how: SyncDeleteHow) -> SyncStep {
        SyncStep::Delete {
            side,
            rel_path: rel.to_string(),
            how,
            target: self.expect(side, rel).await,
            size_hint: None,
            replacement: None,
        }
    }

    pub(super) fn plan(&self, steps: Vec<SyncStep>) -> SyncRun {
        SyncRun {
            left_volume_id: test_volume_id(self.left_id),
            left_root: self.left_root.clone(),
            right_volume_id: test_volume_id(self.right_id),
            right_root: self.right_root.clone(),
            steps,
            progress_interval_ms: 0,
            space_shortfall: SpaceShortfall::Refuse,
            accept_hidden_links: false,
        }
    }

    /// Starts `steps` as a run.
    pub(super) async fn start(&self, steps: Vec<SyncStep>) -> (Arc<CollectorEventSink>, SyncStarted) {
        let events = Arc::new(CollectorEventSink::new());
        let started = self
            .engine
            .start_sync(Arc::clone(&events) as _, self.plan(steps), Initiator::User)
            .await
            .expect("the run starts");
        (events, started)
    }

    /// Starts `steps` and waits for the run to settle.
    pub(super) async fn run(&self, steps: Vec<SyncStep>) -> (Arc<CollectorEventSink>, SyncStarted) {
        let (events, started) = self.start(steps).await;
        settled(&events).await;
        (events, started)
    }
}

/// Both sides on this machine's disk, the right one as a volume of its own (`apart`: a backup
/// drive) or on the left's. Links stay links both ways.
pub(super) async fn both_on_this_machine(apart: bool) -> Rig {
    use SyncSide::Right;
    let mut rig = Rig::local_mem().await;
    let beside = rig.left_root.parent().expect("a scratch folder").to_owned();
    rig.right_root = beside
        .join(&AppName::from_listed_text("R").expect("a plain name"))
        .expect("joins");
    if apart {
        rig.right = crate::host::testing::scratch_disk_root();
        rig.engine
            .volumes()
            .register(&test_volume_id("right"), Arc::clone(&rig.right));
    } else {
        rig.right = Arc::clone(&rig.left);
        rig.right_id = "root";
    }
    rig.mkdir(Right, "").await;
    rig
}

/// `step` as a part of the type replacement at `key` (the replaced entry's path).
pub(super) fn in_replacement(mut step: SyncStep, key: &str) -> SyncStep {
    match &mut step {
        SyncStep::Copy { replacement, .. } | SyncStep::Delete { replacement, .. } => {
            *replacement = Some(key.to_string());
        }
    }
    step
}

/// Waits for `write-settled`.
pub(super) async fn settled(events: &CollectorEventSink) {
    wait_until_async(WAIT, "the run to settle", || {
        !events.settled.lock_ignore_poison().is_empty()
    })
    .await;
}

/// Each step's verdict as `(path, outcome, reason)`, in report order.
pub(super) fn verdicts(events: &CollectorEventSink) -> Vec<(String, SourceItemOutcome, Option<SkipReason>)> {
    events
        .source_items_done
        .lock_ignore_poison()
        .iter()
        .map(|e| (e.source_path.clone(), e.outcome, e.skip_reason))
        .collect()
}

/// How many items the finished run says it left out, per reason, in the order they came up.
pub(super) fn reasons(events: &CollectorEventSink) -> Vec<(SkipReason, usize)> {
    let complete = events.complete.lock_ignore_poison();
    let counted = complete.first().expect("it completed").skip_reasons.iter();
    counted.map(|counted| (counted.reason, counted.count)).collect()
}

/// The verdict reported for `path`.
pub(super) fn verdict_for(
    events: &CollectorEventSink,
    path: &cmdr_fs::app_path::AppPath,
) -> Option<(SourceItemOutcome, Option<SkipReason>)> {
    let native = crate::transfer::volume::failed_path_text(path);
    verdicts(events)
        .into_iter()
        .rev()
        .find(|(p, _, _)| *p == native)
        .map(|(_, outcome, reason)| (outcome, reason))
}
