//! What the history knows of a rollback that was part of a cancel (#2453): it's the same as after
//! a Roll back from the history, so nothing that's home already is offered for an undo again. For a
//! copy and a move on the disk, and a copy between two volumes.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, UNIX_EPOCH};

use cmdr_fs::app_path::{AppPath, AppPathBuf, RelativeAppPath};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::TestDir;
use cmdr_fs::volume::{InMemoryVolume, Volume};
use cmdr_operation_log::rollback::RollbackRefusal;
use cmdr_operation_log::types::{ItemOutcome, NotRollbackableReason, OperationId, RollbackState, SkipReason};

use crate::host::OperationEventSink;
use crate::testing::app_path_of;
use crate::types::{CancelRollbackOutcome, ConflictResolution, WriteOperationPhase, WriteProgressEvent};
use crate::undo_test_support::{Clicks, Journaled, Route, landed};

const NAMES: [&str; 3] = ["a.txt", "b.txt", "c.txt"];

/// The destination, as somebody other than the engine changes it.
#[derive(Clone)]
enum Outside {
    Disk(PathBuf),
    Memory(Arc<InMemoryVolume>),
}

impl Outside {
    /// Writes `bytes` over the file `name`, saved at `modified`.
    fn save(&self, name: &str, bytes: &[u8], modified: u64) {
        match self {
            Self::Disk(folder) => {
                let path = folder.join(name);
                std::fs::write(&path, bytes).expect("the file saves");
                date(&path, modified);
            }
            Self::Memory(volume) => {
                let path = AppPath::from_normalized(&format!("/{name}"))
                    .expect("canonical")
                    .to_owned();
                volume.replace_file_from_outside(&path, bytes.to_vec(), modified);
            }
        }
    }
}

fn date(path: &Path, modified: u64) {
    let file = std::fs::File::options().write(true).open(path).expect("opens");
    file.set_modified(UNIX_EPOCH + Duration::from_secs(modified))
        .expect("dates");
}

/// Three files to copy or move, and where to.
struct World {
    label: &'static str,
    rig: Journaled,
    route: Route,
    from: (Arc<dyn Volume>, AppPathBuf),
    to: (Arc<dyn Volume>, AppPathBuf),
    outside: Outside,
    _disk: Option<TestDir>,
}

impl World {
    async fn on_the_disk(is_move: bool) -> Self {
        let rig = Journaled::new();
        let disk = TestDir::new("own-rollback");
        for side in ["from", "to"] {
            std::fs::create_dir(disk.join(side)).expect("mkdir");
        }
        let root = crate::host::testing::scratch_disk_root();
        let picked = NAMES.map(|name| disk.join("from").join(name));
        let world = Self {
            label: if is_move {
                "a move on the disk"
            } else {
                "a copy on the disk"
            },
            rig,
            route: Route::on_the_disk(is_move),
            from: (Arc::clone(&root), app_path_of(&disk.join("from"))),
            to: (root, app_path_of(&disk.join("to"))),
            outside: Outside::Disk(disk.join("to")),
            _disk: Some(disk),
        };
        world.seed().await;
        // Older than every later save: APFS moves a file's birth back to a modification date before
        // it, and the undo would rightly take a file born at another moment for another file.
        for path in picked {
            date(&path, 1_600_000_000);
        }
        world
    }

    async fn between_volumes() -> Self {
        let rig = Journaled::new();
        let volume = |id: &str| {
            let volume = Arc::new(InMemoryVolume::new(id).with_space_info(10_000_000, 10_000_000));
            rig.engine
                .volumes()
                .register(id, Arc::clone(&volume) as Arc<dyn Volume>);
            volume
        };
        let (from, to) = (volume("own-from"), volume("own-to"));
        let root = || AppPath::from_normalized("/").expect("canonical").to_owned();
        let world = Self {
            label: "a copy between volumes",
            rig,
            route: Route {
                is_move: false,
                from: "own-from",
                to: "own-to",
            },
            from: (from, root()),
            to: (Arc::clone(&to) as Arc<dyn Volume>, root()),
            outside: Outside::Memory(to),
            _disk: None,
        };
        world.seed().await;
        world
    }

    async fn all() -> [Self; 3] {
        [
            Self::on_the_disk(false).await,
            Self::on_the_disk(true).await,
            Self::between_volumes().await,
        ]
    }

    /// The copies: a move's own rollback is a few renames, which a stop lets finish.
    async fn copies() -> [Self; 2] {
        [Self::on_the_disk(false).await, Self::between_volumes().await]
    }

    async fn seed(&self) {
        for name in NAMES {
            self.put(&self.from, name).await;
        }
    }

    async fn put(&self, side: &(Arc<dyn Volume>, AppPathBuf), name: &str) {
        let bytes = name.as_bytes();
        side.0
            .create_file(&under(&side.1, name), bytes)
            .await
            .expect("the file is made");
    }

    /// Transfers `names` with `clicks`, and answers the operation with how its rollback ended.
    async fn transfer(
        &self,
        names: &[&str],
        policy: ConflictResolution,
        clicks: Clicks,
    ) -> (OperationId, CancelRollbackOutcome) {
        let sources = names.iter().map(|name| under(&self.from.1, name)).collect();
        let sink: Arc<dyn OperationEventSink> = Arc::new(clicks);
        let id = self.rig.transfer(self.route, sources, &self.to.1, policy, sink).await;
        let cancelled = self.rig.events.cancelled.lock_ignore_poison();
        assert_eq!(cancelled.len(), 1, "{}: the cancel arrived", self.label);
        (id, cancelled[0].rollback.outcome)
    }

    async fn holds(&self, side: &(Arc<dyn Volume>, AppPathBuf), name: &str) -> bool {
        side.0.exists(&under(&side.1, name)).await
    }

    /// Everything is as before the transfer.
    async fn assert_all_home(&self) {
        for name in NAMES {
            assert!(self.holds(&self.from, name).await, "{}: {name} is home", self.label);
            assert!(
                !self.holds(&self.to, name).await,
                "{}: {name} is gone there",
                self.label
            );
        }
    }

    fn state(&self, id: &OperationId) -> RollbackState {
        self.rig.row(id).rollback_state
    }

    /// How many of `id`'s rows ended as `outcome`.
    fn rows(&self, id: &OperationId, outcome: ItemOutcome) -> usize {
        self.rig.items(id).iter().filter(|row| row.outcome == outcome).count()
    }

    /// An undo now finds nothing to do, and says so.
    async fn assert_no_second_undo(&self, id: &OperationId) {
        let report = self.rig.undo(id).await;
        assert_eq!(
            report.operations[0].refusal,
            Some(RollbackRefusal::AlreadyRolledBack),
            "{}: {report:?}",
            self.label
        );
    }
}

fn under(folder: &AppPath, name: &str) -> AppPathBuf {
    folder
        .join_relative(RelativeAppPath::new(name).expect("a plain name"))
        .expect("canonical")
}

/// The rollback has gone through at least one item.
fn undoing(event: &WriteProgressEvent) -> bool {
    event.phase == WriteOperationPhase::RollingBack && event.current_file.is_some()
}

/// The rollback began, and hasn't touched anything.
fn about_to_undo(event: &WriteProgressEvent) -> bool {
    event.phase == WriteOperationPhase::RollingBack
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cancel_that_took_everything_back_leaves_nothing_to_undo() {
    for world in World::all().await {
        let album = under(&world.from.1, "album");
        for folder in [&album, &under(&album, "empty")] {
            world.from.0.create_directory(folder).await.expect("mkdir");
        }
        world
            .from
            .0
            .create_file(&under(&album, "x.txt"), b"x")
            .await
            .expect("seed");
        let clicks = Clicks::on(&world.rig).then_cancel(landed(4), true);
        let names = ["album", "a.txt", "b.txt", "c.txt"];

        let (id, outcome) = world.transfer(&names, ConflictResolution::Skip, clicks).await;

        let label = world.label;
        assert_eq!(outcome, CancelRollbackOutcome::RolledBack, "{label}");
        world.assert_all_home().await;
        assert!(!world.holds(&world.to, "album").await, "{label}");
        assert_eq!(world.state(&id), RollbackState::RolledBack, "{label}");
        let items = world.rig.items(&id);
        assert!(!items.is_empty(), "{label}: it's all on record");
        assert!(
            items.iter().all(|row| row.outcome == ItemOutcome::RolledBack),
            "{label}: {items:?}"
        );
        world.assert_no_second_undo(&id).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cancel_that_had_to_leave_a_file_can_be_finished_from_the_history() {
    for world in World::all().await {
        let outside = world.outside.clone();
        let clicks = Clicks::on(&world.rig).then(landed(3), move |engine, id| {
            outside.save("a.txt", b"somebody's own words", 1_700_000_000);
            engine.cancel_write_operation(id, true);
        });

        let (id, outcome) = world.transfer(&NAMES, ConflictResolution::Skip, clicks).await;

        let label = world.label;
        assert_eq!(outcome, CancelRollbackOutcome::PartiallyRolledBack, "{label}");
        assert_eq!(world.state(&id), RollbackState::PartiallyRolledBack, "{label}");
        assert_eq!(world.rows(&id, ItemOutcome::RolledBack), 2, "{label}");
        let items = world.rig.items(&id);
        let left = items
            .iter()
            .find(|row| row.outcome == ItemOutcome::Skipped)
            .unwrap_or_else(|| panic!("{label}: the file that stayed: {items:?}"));
        assert_eq!(left.rollback_skip_reason, Some(SkipReason::Drift), "{label}");
        assert!(left.source_path.ends_with("a.txt"), "{label}: {left:?}");

        // It's what the transfer landed again, so now it can go.
        let landed_at = u64::try_from(left.mtime.expect("a dated row")).expect("after 1970");
        world.outside.save("a.txt", b"a.txt", landed_at);
        let report = world.rig.undo(&id).await;

        assert_eq!((report.restored, report.skipped), (1, 0), "{label}: {report:?}");
        world.assert_all_home().await;
        assert_eq!(world.state(&id), RollbackState::RolledBack, "{label}");
        world.assert_no_second_undo(&id).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rollback_stopped_halfway_leaves_the_rest_to_the_next_undo() {
    for world in World::copies().await {
        let clicks = Clicks::on(&world.rig)
            .then_cancel(landed(3), true)
            .then_cancel(undoing, false);

        let (id, outcome) = world.transfer(&NAMES, ConflictResolution::Skip, clicks).await;

        let label = world.label;
        assert_eq!(outcome, CancelRollbackOutcome::PartiallyRolledBack, "{label}");
        assert_eq!(world.state(&id), RollbackState::PartiallyRolledBack, "{label}");
        assert_eq!(world.rows(&id, ItemOutcome::RolledBack), 1, "{label}");
        assert_eq!(world.rows(&id, ItemOutcome::Done), 2, "{label}: these still wait");

        let report = world.rig.undo(&id).await;

        assert_eq!((report.restored, report.skipped), (2, 0), "{label}: {report:?}");
        world.assert_all_home().await;
        assert_eq!(world.state(&id), RollbackState::RolledBack, "{label}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rollback_stopped_before_it_did_anything_changes_nothing() {
    for world in World::copies().await {
        let clicks = Clicks::on(&world.rig)
            .then_cancel(landed(3), true)
            .then_cancel(about_to_undo, false);

        let (id, outcome) = world.transfer(&NAMES, ConflictResolution::Skip, clicks).await;

        let label = world.label;
        assert_eq!(outcome, CancelRollbackOutcome::NotRolledBack, "{label}");
        assert_eq!(world.state(&id), RollbackState::Rollbackable, "{label}");
        assert_eq!(world.rows(&id, ItemOutcome::Done), 3, "{label}");
        let report = world.rig.undo(&id).await;
        assert_eq!((report.restored, report.skipped), (3, 0), "{label}: {report:?}");
        world.assert_all_home().await;
    }
}

/// The file that stood there is gone, whatever the rollback did with the ones it made.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cancel_after_a_file_was_replaced_still_cannot_be_undone() {
    for world in World::all().await {
        world.put(&world.to, "b.txt").await;
        let clicks = Clicks::on(&world.rig).then_cancel(landed(3), true);

        let (id, _) = world.transfer(&NAMES, ConflictResolution::Overwrite, clicks).await;

        let row = world.rig.row(&id);
        assert_eq!(
            (row.rollback_state, row.not_rollbackable_reason),
            (RollbackState::NotRollbackable, Some(NotRollbackableReason::Overwrote)),
            "{}",
            world.label
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_plain_cancel_can_be_undone_as_ever() {
    for world in World::all().await {
        let clicks = Clicks::on(&world.rig).then_cancel(landed(1), false);

        // Two go one after the other, where three between volumes go side by side.
        let (id, outcome) = world.transfer(&NAMES[..2], ConflictResolution::Skip, clicks).await;

        let label = world.label;
        assert_eq!(outcome, CancelRollbackOutcome::NotRolledBack, "{label}");
        assert_eq!(world.state(&id), RollbackState::Rollbackable, "{label}");
        assert_eq!(world.rows(&id, ItemOutcome::Done), 1, "{label}: one landed");
        let report = world.rig.undo(&id).await;
        assert_eq!(report.skipped, 0, "{label}: {report:?}");
        world.assert_all_home().await;
    }
}
