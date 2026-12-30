//! Local copies and moves that carry on past an item that fails (`carry_on.rs`): within one disk and
//! between two (which stages first), with what stays, what the history says, and what an undo does.
//!
//! The failure most cells use is a file that goes away under the operation, which is the one that every
//! machine can have: an unreadable file stops nobody running as root, as the Linux container does.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::TestDir;
use cmdr_operation_log::types::{NotTransferredReason, OperationId};

use crate::event_sinks::CollectorEventSink;
use crate::host::{OperationEventSink, OwnWrites};
use crate::state::WriteOperationState;
use crate::testing::{TestOperations, app_path_of};
use crate::transfer::move_op::test_support::run_local_move_engine;
use crate::types::{ConflictResolution, NotTransferred, SourceItemOutcome, WriteOperationConfig, WriteOperationError};
use crate::undo_test_support::{Clicks, Journaled, Route, landed};

const FILES: [&str; 6] = [
    "photos/a.txt",
    "photos/deep/er/bad.txt",
    "photos/deep/er/ok.txt",
    "photos/deep/side.txt",
    "photos/z.txt",
    "zeta/last.txt",
];
const BAD: &str = "photos/deep/er/bad.txt";
const PICKED: [&str; 2] = ["photos", "zeta"];

/// Takes `victim` away once the operation is about to write a file named `at`.
struct TakesAway {
    at: &'static str,
    victim: Mutex<Option<PathBuf>>,
}

impl OwnWrites for TakesAway {
    fn announce(&self, path: &Path) {
        if path.file_name().is_some_and(|name| name == self.at)
            && let Some(victim) = self.victim.lock_ignore_poison().take()
        {
            let gone = match victim.is_dir() {
                true => std::fs::remove_dir_all(&victim),
                false => std::fs::remove_file(&victim),
            };
            gone.expect("it goes");
        }
    }
}

struct Rig {
    journaled: Journaled,
    dir: TestDir,
}

impl Rig {
    /// `staged`: every item counts as another disk's, so a move copies first. `victim` goes once a file
    /// named `at` is about to be written.
    fn new(staged: bool, at: &'static str, victim: &str) -> Self {
        let dir = TestDir::new("carry-on");
        for path in FILES {
            write(&dir.join("from").join(path), path);
        }
        std::fs::create_dir(dir.join("to")).expect("mkdir");
        let takes_away = Arc::new(TakesAway {
            at,
            victim: Mutex::new(Some(dir.join("from").join(victim))),
        });
        let journaled = Journaled::with(|engine| {
            let engine = engine.carrying_on_past_failures().own_writes(takes_away);
            match staged {
                true => engine.items_on_another_disk(|_| true),
                false => engine,
            }
        });
        Self { journaled, dir }
    }

    async fn run(&self, is_move: bool, policy: ConflictResolution) -> OperationId {
        self.run_into(is_move, policy, self.journaled.events.clone()).await
    }

    async fn run_into(
        &self,
        is_move: bool,
        policy: ConflictResolution,
        events: Arc<dyn OperationEventSink>,
    ) -> OperationId {
        let sources = PICKED.map(|name| app_path_of(&self.dir.join("from").join(name)));
        let into = app_path_of(&self.dir.join("to"));
        self.journaled
            .transfer(Route::on_the_disk(is_move), sources.to_vec(), &into, policy, events)
            .await
    }

    fn finished(&self) -> NotTransferred {
        finished(&self.journaled.events)
    }

    fn at_source(&self, path: &str) -> bool {
        holds(&self.dir.join("from").join(path), path)
    }

    fn at_dest(&self, path: &str) -> bool {
        holds(&self.dir.join("to").join(path), path)
    }

    fn scratch_left(&self) -> Vec<PathBuf> {
        let entries = std::fs::read_dir(self.dir.join("to")).expect("reads").flatten();
        let names = entries.map(|entry| entry.path());
        names.filter(|path| path.to_string_lossy().contains(".cmdr-")).collect()
    }
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().expect("a folder")).expect("mkdir");
    std::fs::write(path, text).expect("write");
}

fn holds(path: &Path, text: &str) -> bool {
    std::fs::read(path).is_ok_and(|bytes| bytes == text.as_bytes())
}

fn finished(events: &CollectorEventSink) -> NotTransferred {
    let complete = events.complete.lock_ignore_poison();
    let failed = events.errors.lock_ignore_poison();
    let complete = complete
        .first()
        .unwrap_or_else(|| panic!("it goes through: {failed:?}"));
    complete
        .not_transferred
        .clone()
        .expect("❗ and says what it couldn't transfer")
}

// ---- Copy ----

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_local_copy_lists_the_file_that_left_and_lands_the_rest() {
    let rig = Rig::new(false, "last.txt", "photos/a.txt");
    let id = rig.run(false, ConflictResolution::Skip).await;
    assert!(
        rig.journaled.events.complete.lock_ignore_poison()[0]
            .not_transferred
            .is_none(),
        "it had landed"
    );
    drop(id);

    let rig = Rig::new(false, "side.txt", "photos/z.txt");
    let id = rig.run(false, ConflictResolution::Skip).await;
    let list = rig.finished();
    assert_eq!((list.files, list.items.len()), (1, 1), "{list:?}");
    assert!(list.items[0].path.ends_with("from/photos/z.txt"), "{list:?}");
    assert!(matches!(
        list.items[0].reason,
        WriteOperationError::SourceNotFound { .. }
    ));
    for path in FILES {
        assert_eq!(rig.at_dest(path), path != "photos/z.txt", "{path}");
    }
    assert_eq!(rig.journaled.row(&id).items_done, 5);

    let report = rig.journaled.undo(&id).await;
    assert!(report.operations[0].refusal.is_none(), "{report:?}");
    assert!(
        !rig.dir.join("to/photos").exists() && !rig.dir.join("to/zeta").exists(),
        "{report:?}"
    );
    assert!(rig.at_source("photos/a.txt"));
}

// ---- Move rule 5: a staged move publishes what made it, and removes only those originals ----

/// ❗ And rule 1 with it: what failed isn't in the ledger, and its folders stay at every depth.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_between_disks_publishes_what_made_it_and_removes_only_those() {
    let rig = Rig::new(true, "ok.txt", "photos/deep/side.txt");
    // What stays has to be there to see it stay: a file somebody adds beside the one that left.
    let id = rig.run(true, ConflictResolution::Skip).await;
    let list = rig.finished();
    assert_eq!(list.files, 1, "{list:?}");
    assert!(list.items[0].path.ends_with("from/photos/deep/side.txt"), "{list:?}");
    for path in FILES {
        assert_eq!(rig.at_dest(path), path != "photos/deep/side.txt", "{path}");
        assert!(!rig.at_source(path), "{path}");
    }
    assert!(rig.scratch_left().is_empty(), "{:?}", rig.scratch_left());

    let report = rig.journaled.undo(&id).await;
    assert!(report.operations[0].refusal.is_none(), "{report:?}");
    for path in FILES {
        assert_eq!(
            rig.at_source(path),
            path != "photos/deep/side.txt",
            "{path}: {report:?}"
        );
    }
}

/// The two engines by hand, for the failure that leaves the original standing on any machine: an
/// Overwrite of a file the OS can't tell from its source, which refuses before it touches either.
struct ByHand {
    dir: TestDir,
    state: Arc<WriteOperationState>,
    events: Arc<CollectorEventSink>,
    _engine: TestOperations,
}

impl ByHand {
    fn new() -> Self {
        let dir = TestDir::new("carry-on-by-hand");
        for path in FILES {
            write(&dir.join("from").join(path), path);
        }
        std::fs::create_dir(dir.join("to")).expect("mkdir");
        let engine = TestOperations::new();
        Self {
            dir,
            state: Arc::new(engine.new_operation_state(Duration::ZERO).carrying_on()),
            events: Arc::new(CollectorEventSink::new()),
            _engine: engine,
        }
    }

    fn at(&self, side: &str, path: &str) -> PathBuf {
        self.dir.join(side).join(path)
    }

    fn move_it(&self, staged: bool, picked: &[&str]) -> Result<(), WriteOperationError> {
        let sources: Vec<PathBuf> = picked.iter().map(|name| self.at("from", name)).collect();
        let config = WriteOperationConfig {
            conflict_resolution: ConflictResolution::Overwrite,
            ..WriteOperationConfig::default()
        };
        let into = self.dir.join("to");
        run_local_move_engine(staged, &*self.events, "by-hand", &self.state, &sources, &into, &config)
    }

    fn verdict(&self, picked: &str) -> SourceItemOutcome {
        let done = self.events.source_items_done.lock_ignore_poison();
        let path = crate::wire_paths::engine_text(&self.at("from", picked));
        done.iter()
            .rfind(|event| event.source_path == path)
            .expect("a verdict")
            .outcome
    }
}

/// ❗ Rule 1 while the copy phase of a staged move fails: the original still stands there, in a folder of
/// its own, and neither it nor a folder above it goes with the ones that made it.
#[cfg(unix)] // Windows makes no file with that name.
#[test]
fn a_staged_move_keeps_an_original_it_couldnt_copy_and_every_folder_above_it() {
    let by_hand = ByHand::new();
    // A FAT stick on Linux takes no name with a trailing period.
    let refused = "photos/deep/alone/refused.";
    write(&by_hand.at("from", refused), refused);
    let taken = by_hand.at("to", refused);
    write(&taken, "the person's own");
    by_hand
        .state
        .destination_names
        .resolve(crate::fat_on_linux_test_support::fat_on_linux);

    by_hand.move_it(true, &PICKED).expect("the move goes through");

    let list = finished(&by_hand.events);
    assert_eq!((list.files, list.items.len()), (1, 1), "{list:?}");
    assert!(
        matches!(list.items[0].reason, WriteOperationError::InvalidName { .. }),
        "{list:?}"
    );
    assert!(list.items[0].original_stands, "{list:?}");
    assert!(holds(&taken, "the person's own"), "❗ the original");
    assert!(holds(&by_hand.at("from", refused), refused), "❗ the only copy");
    for path in FILES {
        assert!(!by_hand.at("from", path).exists(), "{path} moved");
        assert!(holds(&by_hand.at("to", path), path), "{path}");
    }
    assert!(!by_hand.at("from", "zeta").exists());
    assert_eq!(by_hand.verdict("photos"), SourceItemOutcome::Failed);
    assert!(
        by_hand.events.conflicts.lock_ignore_poison().is_empty(),
        "nobody was asked"
    );
}

/// ❗ Rules 1, 3, and 5 for a folder that merges: the child that failed and every folder above it stay,
/// the original stands, and everything else moves. Within one disk (a rename each) and between two.
#[test]
fn a_local_merge_keeps_the_failed_child_its_folders_and_the_original() {
    for staged in [false, true] {
        let by_hand = ByHand::new();
        let (incoming, taken) = (by_hand.at("from", BAD), by_hand.at("to", BAD));
        write(&taken, "the person's own");
        // The staged copy is what meets the original there.
        let in_staging = by_hand.at("to", ".cmdr-staging-by-hand").join(BAD);
        let _unknown = cmdr_fs::testing::hide_identity_of(&[&incoming, &taken, &in_staging]);

        by_hand.move_it(staged, &PICKED).expect("the move goes through");

        let list = finished(&by_hand.events);
        assert_eq!((list.files, list.items.len()), (1, 1), "{staged}: {list:?}");
        assert_eq!(
            list.items[0].path,
            crate::wire_paths::engine_text(&incoming),
            "{staged}"
        );
        assert!(list.items[0].original_stands, "{staged}: {list:?}");
        assert!(holds(&taken, "the person's own"), "{staged}: ❗ the original");
        for path in FILES {
            assert_eq!(holds(&by_hand.at("from", path), path), path == BAD, "{staged}: {path}");
            assert_eq!(holds(&by_hand.at("to", path), path), path != BAD, "{staged}: {path}");
        }
        assert!(!by_hand.at("from", "zeta").exists(), "{staged}");
        assert_eq!(by_hand.verdict("photos"), SourceItemOutcome::Failed, "{staged}");
        assert!(
            !by_hand.at("to", ".cmdr-staging-by-hand").exists(),
            "{staged}: no scratch"
        );
    }
}

/// The same for a picked file.
#[test]
fn a_picked_file_whose_overwrite_fails_stays_and_the_rest_moves() {
    for staged in [false, true] {
        let by_hand = ByHand::new();
        let incoming = by_hand.at("from", "loose.txt");
        write(&incoming, "loose");
        let taken = by_hand.at("to", "loose.txt");
        write(&taken, "the person's own");
        let in_staging = by_hand.at("to", ".cmdr-staging-by-hand").join("loose.txt");
        let _unknown = cmdr_fs::testing::hide_identity_of(&[&incoming, &taken, &in_staging]);

        by_hand
            .move_it(staged, &["loose.txt", "photos"])
            .expect("the move goes through");

        let list = finished(&by_hand.events);
        assert_eq!(list.files, 1, "{staged}: {list:?}");
        assert!(matches!(
            list.items[0].reason,
            WriteOperationError::CantTellIfSameFile { .. }
        ));
        assert!(list.items[0].original_stands);
        assert!(
            holds(&incoming, "loose") && holds(&taken, "the person's own"),
            "{staged}"
        );
        assert!(
            holds(&by_hand.at("to", BAD), BAD) && !by_hand.at("from", "photos").exists(),
            "{staged}"
        );
        assert_eq!(by_hand.verdict("loose.txt"), SourceItemOutcome::Failed, "{staged}");
        assert!(
            !by_hand.at("to", ".cmdr-staging-by-hand").exists(),
            "{staged}: no scratch"
        );
    }
}

/// Takes the other of two files away once one of them is about to move, whichever a disk lists first.
struct TakesTheOther(PathBuf, Mutex<bool>);

impl OwnWrites for TakesTheOther {
    fn announce(&self, path: &Path) {
        let other = match path.file_name().and_then(|name| name.to_str()) {
            Some("one.txt") => "two.txt",
            Some("two.txt") => "one.txt",
            _ => return,
        };
        if !std::mem::replace(&mut *self.1.lock_ignore_poison(), true) {
            std::fs::remove_file(self.0.join(other)).expect("it goes");
        }
    }
}

/// A child that leaves while its folder merges is listed, and what comes after moves.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_merge_on_one_disk_goes_on_past_a_child_that_left() {
    let dir = TestDir::new("carry-on-merge");
    let photos = dir.join("from/photos");
    for name in ["one.txt", "two.txt"] {
        write(&photos.join(name), name);
    }
    write(&dir.join("from/zeta/last.txt"), "last");
    std::fs::create_dir_all(dir.join("to/photos")).expect("mkdir");
    let other = Arc::new(TakesTheOther(photos.clone(), Mutex::new(false)));
    let journaled = Journaled::with(|engine| engine.carrying_on_past_failures().own_writes(other));
    let picked = PICKED.map(|name| app_path_of(&dir.join("from").join(name))).to_vec();
    let into = app_path_of(&dir.join("to"));
    let events = journaled.events.clone();
    let route = Route::on_the_disk(true);
    journaled
        .transfer(route, picked, &into, ConflictResolution::Skip, events)
        .await;

    let list = finished(&journaled.events);
    assert_eq!(list.files, 1, "{list:?}");
    assert!(matches!(
        list.items[0].reason,
        WriteOperationError::SourceNotFound { .. }
    ));
    let moved = ["one.txt", "two.txt"].map(|name| holds(&dir.join("to/photos").join(name), name));
    assert_eq!(moved.iter().filter(|moved| **moved).count(), 1);
    assert!(holds(&dir.join("to/zeta/last.txt"), "last"));
}

// ---- A cancel ----

/// A copy that keeps what landed or takes it back, and a move between disks: each stops, and still says
/// what had failed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cancelled_local_transfer_lists_what_had_failed() {
    for (is_move, staged, rolls_back) in [(false, false, false), (false, false, true), (true, true, false)] {
        let rig = Rig::new(staged, "side.txt", "photos/z.txt");
        let cancels = Clicks::on(&rig.journaled).then_cancel(landed(5), rolls_back);
        rig.run_into(is_move, ConflictResolution::Skip, Arc::new(cancels)).await;
        let events = &rig.journaled.events;
        let cancelled = events.cancelled.lock_ignore_poison();
        assert_eq!(cancelled.len(), 1, "{:?}", events.errors.lock_ignore_poison());
        let list = cancelled[0].not_transferred.clone().expect("❗ what had failed");
        assert_eq!(list.files, 1, "{list:?}");
        assert!(list.items[0].path.ends_with("from/photos/z.txt"), "{list:?}");
        assert!(rig.at_source("photos/a.txt") && rig.at_source("zeta/last.txt"));
    }
}

// ---- What stops everything ----

/// ❗ The whole folder went: a source that's gone, ❌ not six missing files.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_source_folder_that_left_stops_the_operation() {
    for (is_move, staged) in [(false, false), (true, true)] {
        let rig = Rig::new(staged, "ok.txt", "photos");
        rig.run(is_move, ConflictResolution::Skip).await;
        assert!(rig.journaled.events.complete.lock_ignore_poison().is_empty());
        assert_eq!(rig.journaled.events.errors.lock_ignore_poison().len(), 1);
        assert!(rig.at_source("zeta/last.txt"), "the other one is as it was");
    }
}

/// Between two disks the bytes go through Cmdr's own loop, which opens the source itself: a file it has no
/// rights to read is one item of the list there too, and the rest arrives.
#[cfg(unix)]
#[tokio::test]
async fn a_file_without_read_rights_stays_and_the_rest_goes_to_another_disk() {
    use std::os::unix::fs::PermissionsExt;

    for is_move in [false, true] {
        let rig = Rig::new(true, "no such file", BAD);
        let bad = rig.dir.join("from").join(BAD);
        let rights = |mode| std::fs::set_permissions(&bad, std::fs::Permissions::from_mode(mode)).expect("chmod");
        rights(0o000);
        // Root reads it all the same, as the Linux container does.
        if std::fs::read(&bad).is_ok() {
            return;
        }
        rig.run(is_move, ConflictResolution::Stop).await;
        rights(0o644);

        let left = rig.finished();
        assert_eq!(left.files, 1, "move: {is_move}");
        assert_eq!(left.items[0].path, app_path_of(&bad), "move: {is_move}");
        assert_eq!(
            left.items[0].kind,
            NotTransferredReason::PermissionDenied,
            "move: {is_move}"
        );
        assert!(rig.at_source(BAD) && !rig.at_dest(BAD), "move: {is_move}");
        for path in FILES.iter().filter(|path| **path != BAD) {
            assert!(rig.at_dest(path), "move: {is_move}, {path}");
            assert_eq!(rig.at_source(path), !is_move, "move: {is_move}, {path}");
        }
        assert_eq!(rig.scratch_left(), Vec::<PathBuf>::new(), "move: {is_move}");
    }
}
