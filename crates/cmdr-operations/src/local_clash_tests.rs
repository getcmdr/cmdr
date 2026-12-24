//! A local copy or move that meets the very item it carries, or another item the person picked, on
//! real files through the engine's own start (#2454). `transfer/DETAILS.md` § "Self-collision
//! (duplicating in place)".

use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::{TestDir, symlink};
use cmdr_operation_log::types::{Initiator, OperationId};

use crate::event_sinks::CollectorEventSink;
use crate::host::{OperationEventSink, SinkDecorator};
use crate::testing::{TestOperationLog, TestOperations, app_path_of};
use crate::types::{ConflictResolution, VolumeCopyConfig, WriteProgressEvent};

/// Cancels at the `at`th progress event, with or without rollback.
struct CancelAt {
    inner: Arc<CollectorEventSink>,
    engine: crate::Operations,
    at: usize,
    rollback: bool,
    seen: AtomicUsize,
}

impl SinkDecorator for CancelAt {
    fn inner(&self) -> &dyn OperationEventSink {
        &*self.inner
    }
    fn emit_progress(&self, event: WriteProgressEvent) {
        if self.seen.fetch_add(1, Ordering::SeqCst) == self.at {
            self.engine
                .cancel_write_operation(&OperationId::from_wire(event.operation_id.clone()), self.rollback);
        }
        self.inner.emit_progress(event);
    }
}

struct Rig {
    engine: TestOperations,
    log: TestOperationLog,
    dir: TestDir,
    events: Arc<CollectorEventSink>,
}

impl Rig {
    /// A disk with `from/` and `to/`.
    fn new() -> Self {
        let log = TestOperationLog::opened("hunt");
        let engine = TestOperations::journaling_into(&log);
        engine.register_local_root();
        let dir = TestDir::new("hunt");
        for side in ["from", "to"] {
            std::fs::create_dir(dir.join(side)).unwrap();
        }
        Self {
            engine,
            log,
            dir,
            events: Arc::new(CollectorEventSink::new()),
        }
    }
    fn at(&self, path: &str) -> PathBuf {
        self.dir.join(path)
    }
    fn write(&self, path: &str, bytes: &str) {
        std::fs::create_dir_all(self.at(path).parent().unwrap()).unwrap();
        std::fs::write(self.at(path), bytes).unwrap();
    }
    fn names_in(&self, folder: &str) -> Vec<String> {
        let mut names: Vec<_> = std::fs::read_dir(self.at(folder))
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    async fn transfer(
        &self,
        is_move: bool,
        names: &[&str],
        policy: ConflictResolution,
        events: Arc<dyn OperationEventSink>,
    ) -> OperationId {
        let sources = names
            .iter()
            .map(|name| {
                app_path_of(&match name.strip_prefix("../") {
                    Some(beside) => self.at(beside),
                    None => self.at("from").join(name),
                })
            })
            .collect();
        let dest = app_path_of(&self.at("to")).wire().into_owned();
        let config = VolumeCopyConfig {
            progress_interval_ms: 0,
            conflict_resolution: policy,
            ..VolumeCopyConfig::default()
        };
        let (from, into) = ("root".to_owned(), "root".to_owned());
        let started = if is_move {
            self.engine
                .start_volume_move(events, from, sources, into, dest, config, Initiator::User, None)
                .await
        } else {
            self.engine
                .start_volume_copy(events, from, sources, into, dest, config, Initiator::User, None)
                .await
        };
        cmdr_fs::testing::wait_until_async(Duration::from_secs(5), "the transfer settles", || {
            !self.events.settled.lock_ignore_poison().is_empty()
        })
        .await;
        self.log.writer().flush_blocking().unwrap();
        OperationId::from_wire(started.expect("the transfer starts").operation_id)
    }
    async fn run(&self, is_move: bool, names: &[&str], policy: ConflictResolution) -> OperationId {
        self.transfer(is_move, names, policy, self.events.clone()).await
    }
}

/// Which entry a stat describes.
fn node_of(meta: &std::fs::Metadata) -> (u64, u64) {
    (meta.dev(), meta.ino())
}

fn is_link(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink())
}

#[tokio::test]
async fn rolling_back_a_copy_of_a_broken_link_beside_itself_leaves_the_link() {
    let rig = Rig::new();
    symlink("nowhere", rig.at("to/link")).unwrap();
    // Copy `to/link` into `to`, Overwrite, and roll back once it landed.
    let events = CancelAt {
        inner: rig.events.clone(),
        engine: rig.engine.clone(),
        at: 4,
        rollback: true,
        seen: AtomicUsize::new(0),
    };
    rig.transfer(false, &["../to/link"], ConflictResolution::Overwrite, Arc::new(events))
        .await;
    let cancelled = rig.events.cancelled.lock_ignore_poison();
    assert_eq!(cancelled.len(), 1, "the rollback ran");
    assert!(
        is_link(&rig.at("to/link")),
        "the person's own link is gone: {cancelled:?}"
    );
}

#[tokio::test]
async fn copying_a_broken_link_beside_itself_duplicates_it() {
    let rig = Rig::new();
    symlink("nowhere", rig.at("to/link")).unwrap();
    rig.run(false, &["../to/link"], ConflictResolution::Skip).await;
    assert!(is_link(&rig.at("to/link (1)")), "it was skipped as a clash with itself");
}

/// The same with everything else a person can answer: none of them is asked for.
#[tokio::test]
async fn a_broken_link_copied_into_its_own_folder_is_duplicated_under_every_policy() {
    for policy in [
        ConflictResolution::Stop,
        ConflictResolution::Overwrite,
        ConflictResolution::OverwriteOlder,
        ConflictResolution::Rename,
    ] {
        let rig = Rig::new();
        symlink("nowhere", rig.at("to/link")).unwrap();
        rig.run(false, &["../to/link"], policy).await;
        for name in ["to/link", "to/link (1)"] {
            assert_eq!(
                std::fs::read_link(rig.at(name)).unwrap(),
                Path::new("nowhere"),
                "{policy:?}: {name}"
            );
        }
        assert!(rig.events.conflicts.lock_ignore_poison().is_empty(), "{policy:?}");
    }
}

#[tokio::test]
async fn moving_a_broken_link_into_its_own_folder_leaves_it_as_it_was() {
    let rig = Rig::new();
    symlink("nowhere", rig.at("to/link")).unwrap();
    let before = std::fs::symlink_metadata(rig.at("to/link")).unwrap();
    rig.run(true, &["../to/link"], ConflictResolution::Overwrite).await;
    let after = std::fs::symlink_metadata(rig.at("to/link")).unwrap();
    assert_eq!(node_of(&before), node_of(&after), "the same link stands there");
    assert_eq!(rig.names_in("to"), ["link"]);
    let complete = rig.events.complete.lock_ignore_poison();
    assert_eq!((complete[0].files_processed, complete[0].files_skipped), (1, 0));
}

/// Two broken links of one name are two items: the policy decides, as for any clash.
#[tokio::test]
async fn two_different_broken_links_of_one_name_still_clash() {
    for is_move in [false, true] {
        for (policy, stands) in [
            (ConflictResolution::Skip, "theirs"),
            (ConflictResolution::Overwrite, "mine"),
        ] {
            let rig = Rig::new();
            symlink("mine", rig.at("from/link")).unwrap();
            symlink("theirs", rig.at("to/link")).unwrap();
            rig.run(is_move, &["link"], policy).await;
            assert_eq!(rig.names_in("to"), ["link"], "{policy:?}, move: {is_move}");
            assert_eq!(std::fs::read_link(rig.at("to/link")).unwrap(), Path::new(stands));
            let skipped = usize::from(policy == ConflictResolution::Skip);
            assert_eq!(rig.events.complete.lock_ignore_poison()[0].files_skipped, skipped);
        }
    }
}

/// What the link leads to is asked first, so one that leads somewhere is what it was.
#[tokio::test]
async fn a_link_to_a_live_file_is_still_duplicated_beside_itself_and_stays_on_a_move() {
    for is_move in [false, true] {
        let rig = Rig::new();
        rig.write("to/live.txt", "live");
        symlink("live.txt", rig.at("to/link")).unwrap();
        rig.run(is_move, &["../to/link"], ConflictResolution::Skip).await;
        let expected: &[&str] = if is_move {
            &["link", "live.txt"]
        } else {
            &["link", "link (1)", "live.txt"]
        };
        assert_eq!(rig.names_in("to"), expected);
        assert!(is_link(&rig.at("to/link")));
        assert_eq!(rig.events.complete.lock_ignore_poison()[0].files_skipped, 0);
    }
}

#[tokio::test]
async fn copying_a_folder_and_the_file_beside_it_up_a_level_keeps_the_file() {
    let rig = Rig::new();
    rig.write("to/sel/sel/x.txt", "inner");
    rig.write("to/sel/x.txt", "outer");
    // `to/sel/sel` merges into `to/sel`, where the other picked item is waiting.
    rig.run(
        false,
        &["../to/sel/sel", "../to/sel/x.txt"],
        ConflictResolution::Overwrite,
    )
    .await;
    let now = std::fs::read_to_string(rig.at("to/sel/x.txt")).unwrap();
    assert_eq!(now, "outer", "a copy replaced a file it was asked to copy");
}
