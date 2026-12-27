//! An original something else holds as it goes back to its name: tried again, never over
//! anything, and named for the person when it stays held. All three places that put one back:
//! a displaced entry, a landing that didn't work, and a volume's displaced destination.

use cmdr_operation_log::types::OperationId;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use super::*;
use crate::displaced_entry::displace_with_directory;
use crate::host::Announced;
use crate::in_flight_temps::Ledger;
use crate::ledger::CopyTransaction;
use crate::operation_intent::StopRequest;
use crate::overwrite::{PostLanding, Staged, safe_overwrite_dir, stage_and_land_file};
use crate::testing::TestOperations;
use crate::transfer::volume::displace_destination;
use crate::transfer::volume::held_volume::{HeldVolume, busy_error};
use crate::types::{KeptAsideReason, RecoveredOriginal, WriteOperationError};
use cmdr_fs::app_path;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::{TestDir, test_volume_id};
use cmdr_fs::volume::InMemoryVolume;

/// The tries one held file gets: the first, and one after each wait.
const ALL_TRIES: usize = 5;

struct Op {
    dir: TestDir,
    ledger: Ledger,
    state: Arc<WriteOperationState>,
}

impl Op {
    fn new(tag: &str) -> Self {
        let ledger = Ledger::for_test();
        let state = TestOperations::new()
            .new_operation_state(Duration::from_millis(50))
            .with_journal_volumes(test_volume_id("put-back-source"), test_volume_id("put-back-dest"))
            .with_in_flight_ledger(ledger.clone());
        let op = Self {
            dir: TestDir::new(tag),
            ledger,
            state: Arc::new(state),
        };
        std::fs::write(op.name(), "mine").unwrap();
        op
    }

    fn name(&self) -> PathBuf {
        self.dir.join("notes.txt")
    }

    /// The first `tries` renames home meet a held file, with `meanwhile` run at the first.
    fn held_for(&self, tries: usize, meanwhile: impl Fn() + Send + 'static) {
        self.state.put_back_waits.script_local(move |tried| {
            if tried == 0 {
                meanwhile();
            }
            (tried < tries).then(busy)
        });
    }

    /// Everything in the folder that wears an aside's name.
    fn asides(&self) -> Vec<PathBuf> {
        std::fs::read_dir(&*self.dir)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.to_string_lossy().contains(cmdr_fs::staging::STAGING_ASIDE_MARKER))
            .collect()
    }

    /// The person's file is whole at its one aside, with its record, and `kept` says so.
    fn assert_waits_at_its_aside(&self, kept: &[RecoveredOriginal]) {
        let asides = self.asides();
        assert_eq!(asides.len(), 1, "{asides:?}");
        assert_eq!(std::fs::read_to_string(&asides[0]).unwrap(), "mine");
        assert_eq!(self.ledger.live_paths(), asides, "its record waits for the sweep");
        assert_eq!(
            kept,
            [RecoveredOriginal::new(&self.name(), &asides[0], KeptAsideReason::InUse)]
        );
    }

    /// Somebody's new file has the name, and the person's own is beside it, settled and named.
    fn assert_beside_theirs(&self, kept: &[RecoveredOriginal]) {
        assert_eq!(std::fs::read_to_string(self.name()).unwrap(), "theirs");
        let beside = self.dir.join("notes (recovered).txt");
        assert_eq!(std::fs::read_to_string(&beside).unwrap(), "mine");
        assert_eq!(
            kept,
            [RecoveredOriginal::new(
                &self.name(),
                &beside,
                KeptAsideReason::FolderTookName
            )]
        );
        assert_eq!(self.asides(), Vec::<PathBuf>::new());
        assert_eq!(self.ledger.live_paths(), Vec::<PathBuf>::new());
    }

    fn assert_home(&self) {
        assert_eq!(std::fs::read_to_string(self.name()).unwrap(), "mine");
        assert_eq!(self.asides(), Vec::<PathBuf>::new());
        assert_eq!(self.ledger.live_paths(), Vec::<PathBuf>::new());
    }

    fn kept(&self) -> Vec<RecoveredOriginal> {
        self.state.kept_originals.lock_ignore_poison().clone()
    }

    /// A folder took the file's name, and the reversal puts the file back.
    fn undo_a_folder_over_it(&self) -> Vec<RecoveredOriginal> {
        let mut transaction = CopyTransaction::new();
        transaction.record_displaced(displace_with_directory(&self.state, &self.name()).unwrap());
        std::fs::remove_dir(self.name()).unwrap();
        transaction.restore_displaced();
        transaction.commit_keeping_displaced_aside()
    }

    /// A file lands over it, and the landing's own rename fails.
    fn land_over_it_and_fail(&self) -> WriteOperationError {
        // Only the two-step way sets an original aside.
        self.state.scope().replace_hook().refuse();
        let park = self.state.scope().aside_park().park_next_overwrite();
        let mut temp = PathBuf::new();
        std::thread::scope(|threads| {
            let (tell, told) = std::sync::mpsc::channel::<PathBuf>();
            let landing = threads.spawn(move || {
                stage_and_land_file(
                    &self.state,
                    Announced::assumed(&self.name()),
                    true,
                    PostLanding::Apply,
                    |target| {
                        std::fs::write(target, "new").unwrap();
                        tell.send(target.to_path_buf()).unwrap();
                        Ok(Staged::bytes(3))
                    },
                )
                .map(|_| ())
            });
            assert!(park.wait_until_parked(Duration::from_secs(30)));
            temp.push(told.recv().unwrap());
            std::fs::remove_file(&temp).unwrap();
            park.release();
            landing.join().unwrap().expect_err("nothing to land")
        })
    }
}

fn busy() -> io::Error {
    io::Error::from_raw_os_error(OsErrorClass::Busy.host_code().expect("every desktop OS has one"))
}

#[test]
fn a_displaced_entry_held_for_a_moment_goes_home() {
    let op = Op::new("put_back_entry_moment");
    op.held_for(1, || {});
    assert_eq!(op.undo_a_folder_over_it(), []);
    op.assert_home();
}

#[test]
fn a_displaced_entry_held_throughout_waits_at_its_aside_and_is_named() {
    let op = Op::new("put_back_entry_held");
    op.held_for(usize::MAX, || {});
    let kept = op.undo_a_folder_over_it();
    op.assert_waits_at_its_aside(&kept);
}

/// ❗ The name went to somebody else during the wait: both files stay, and the person's is out of
/// its hidden aside and named, ❌ never left there unsaid.
#[test]
fn a_new_file_at_a_displaced_entrys_name_stays_and_the_entry_goes_beside_it() {
    let op = Op::new("put_back_entry_taken");
    let name = op.name();
    op.held_for(1, move || std::fs::write(&name, "theirs").unwrap());
    let kept = op.undo_a_folder_over_it();
    op.assert_beside_theirs(&kept);
}

/// A refusal no wait cures leaves it at its aside, which the person hears too.
#[test]
fn a_displaced_entry_refused_for_another_reason_is_named_where_it_waits() {
    let op = Op::new("put_back_entry_refused");
    op.state
        .put_back_waits
        .script_local(|_| Some(io::Error::from(io::ErrorKind::PermissionDenied)));
    let kept = op.undo_a_folder_over_it();
    let asides = op.asides();
    assert_eq!(op.ledger.live_paths(), asides, "its record waits for the sweep");
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].kept_at, crate::wire_paths::engine_text(&asides[0]));
    assert_ne!(kept[0].reason, KeptAsideReason::InUse);
}

/// A stopped copy keeps the half folder, so the file goes beside it. Held throughout, it
/// waits at its aside, and the reason isn't the folder.
#[test]
fn a_stopped_copys_displaced_entry_is_tried_again_too() {
    for tries in [1, usize::MAX] {
        let op = Op::new("put_back_beside");
        let mut transaction = CopyTransaction::new();
        transaction.record_displaced(displace_with_directory(&op.state, &op.name()).unwrap());
        op.held_for(tries, || {});
        let kept = transaction.commit_keeping_displaced_aside();
        if tries == 1 {
            assert_eq!(kept[0].reason, KeptAsideReason::FolderTookName);
            assert_eq!(
                std::fs::read_to_string(op.dir.join("notes (recovered).txt")).unwrap(),
                "mine"
            );
        } else {
            op.assert_waits_at_its_aside(&kept);
        }
    }
}

#[test]
fn an_original_held_for_a_moment_goes_home_after_a_landing_that_failed() {
    let op = Op::new("put_back_landing_moment");
    op.held_for(1, || {});
    op.land_over_it_and_fail();
    op.assert_home();
    assert_eq!(op.kept(), []);
}

#[test]
fn an_original_held_throughout_after_a_failed_landing_is_named_in_the_failure() {
    let op = Op::new("put_back_landing_held");
    op.held_for(usize::MAX, || {});
    let failure = op.land_over_it_and_fail();
    op.assert_waits_at_its_aside(&op.kept());

    let event = crate::transfer_sides::transfer_stop_event(
        &OperationId::from_wire("op"),
        crate::types::WriteOperationType::Copy,
        &op.state,
        failure,
        None,
    );
    assert!(
        matches!(&event.error, WriteOperationError::OriginalsKeptAside { recovered, .. }
            if recovered[0].reason == KeptAsideReason::InUse),
        "{:?}",
        event.error
    );
}

#[test]
fn a_new_file_at_the_name_of_a_failed_landing_stays_and_the_original_goes_beside_it() {
    let op = Op::new("put_back_landing_taken");
    let name = op.name();
    op.held_for(1, move || std::fs::write(&name, "theirs").unwrap());
    op.land_over_it_and_fail();
    op.assert_beside_theirs(&op.kept());
}

#[test]
fn an_original_a_folder_was_moved_over_is_tried_again_too() {
    for tries in [1, usize::MAX] {
        let op = Op::new("put_back_dir_landing");
        op.held_for(tries, || {});
        let failed = safe_overwrite_dir(&op.state, &op.name(), |_| {
            Err(WriteOperationError::Cancelled { message: "".into() })
        });
        assert!(failed.is_err());
        if tries == 1 {
            op.assert_home();
        } else {
            op.assert_waits_at_its_aside(&op.kept());
        }
    }
}

/// A cancel is what sends most originals home, so a wind-down that began with one waits. One
/// more stop ends the wait it lands in, and nothing of the operation waits after it.
#[test]
fn a_stop_during_a_wait_ends_all_waiting_and_each_is_still_tried_once() {
    let op = Op::new("put_back_stop");
    op.state.request_stop(StopRequest::KeepPartials).unwrap();
    let state = Arc::clone(&op.state);
    let tries = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counted = Arc::clone(&tries);
    op.state.put_back_waits.script_local(move |tried| {
        counted.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if tried == 1 {
            // Cancel, pressed again.
            let _ = state.request_stop(StopRequest::KeepPartials);
        }
        Some(busy())
    });
    let try_one = || put_back_local(&op.state, Path::new("aside"), Path::new("name")).unwrap_err();
    try_one();
    assert_eq!(
        tries.swap(0, std::sync::atomic::Ordering::Relaxed),
        2,
        "it waited once, though the operation was stopped"
    );
    try_one();
    assert_eq!(tries.load(std::sync::atomic::Ordering::Relaxed), 1);
}

/// The first stop, landing in a wait of a running operation, ends it too.
#[test]
fn a_cancel_ends_the_wait_it_lands_in() {
    for request in [StopRequest::KeepPartials, StopRequest::RollBack] {
        let op = Op::new("put_back_cancel");
        let began = op.state.intent().load();
        assert!(!stops(&op.state, began));
        op.state.request_stop(request).unwrap();
        assert!(stops(&op.state, began));
        assert!(!op.state.put_back_waits.is_over(), "the wind-down may still wait");
    }
}

/// Quitting waits for nothing: the next launch puts them back.
#[test]
fn a_quit_ends_all_waiting() {
    let op = Op::new("put_back_quit");
    op.state.stop_for_teardown().unwrap();
    assert!(op.state.put_back_waits.is_over());
}

/// A volume's displaced destination, held for `tries` renames home, with `meanwhile` after the
/// first refusal.
async fn restored_on_a_server(
    tries: usize,
    meanwhile: impl Fn(&InMemoryVolume) + Send + Sync + 'static,
) -> (Op, Arc<InMemoryVolume>, Arc<HeldVolume>, String, Vec<RecoveredOriginal>) {
    let op = Op::new("put_back_server");
    let nas = Arc::new(InMemoryVolume::new("Nas"));
    nas.create_file(app_path!("/a.jpg"), b"mine").await.unwrap();
    let held = Arc::new(HeldVolume::over(&nas).on_refusal(move |nas, refused| {
        if refused == 1 {
            meanwhile(nas);
        }
    }));
    let volume = Arc::clone(&held) as Arc<dyn Volume>;
    let displaced = displace_destination(&op.state, &volume, app_path!("/a.jpg"), false)
        .await
        .unwrap()
        .expect("it was there");
    let aside = displaced.aside_app().to_owned();
    held.hold(&aside, tries, busy_error());
    let kept = displaced.restore(&volume).await;
    let kept = kept.map(|kept| kept.of(app_path!("/a.jpg"))).into_iter().collect();
    (op, nas, held, aside.wire().into_owned(), kept)
}

#[tokio::test(start_paused = true)]
async fn a_servers_original_held_for_a_moment_goes_home() {
    let (op, nas, held, aside, kept) = restored_on_a_server(ALL_TRIES - 1, |_| {}).await;
    assert_eq!(kept, []);
    assert!(nas.exists(app_path!("/a.jpg")).await);
    assert_eq!(held.tries_at(&aside), ALL_TRIES);
    assert_eq!(op.ledger.live_paths(), Vec::<PathBuf>::new());
}

/// ❗ Not under a ` (recovered)` name, and no folder is blamed.
#[tokio::test(start_paused = true)]
async fn a_servers_original_held_throughout_waits_at_its_aside_as_in_use() {
    let (op, nas, held, aside, kept) = restored_on_a_server(usize::MAX, |_| {}).await;
    assert_eq!(held.tries_at(&aside), ALL_TRIES);
    assert_eq!(
        (kept[0].kept_at.as_str(), kept[0].reason),
        (aside.as_str(), KeptAsideReason::InUse)
    );
    assert_eq!(op.ledger.live_paths().len(), 1, "its record waits for the sweep");
    assert!(!nas.exists(app_path!("/a.jpg")).await);
    assert!(!nas.exists(app_path!("/a (recovered).jpg")).await);
}

#[tokio::test(start_paused = true)]
async fn a_new_file_at_a_servers_name_stays_and_the_original_beside_it() {
    let (_op, nas, _held, _aside, kept) = restored_on_a_server(1, |nas| {
        nas.plant_symlink(Path::new("/a.jpg"), Path::new("/theirs.jpg"));
    })
    .await;
    assert_eq!(
        (kept[0].kept_at.as_str(), kept[0].reason),
        ("/a (recovered).jpg", KeptAsideReason::FolderTookName)
    );
    assert!(nas.get_metadata(app_path!("/a.jpg")).await.unwrap().is_symlink);
    assert_eq!(
        nas.get_metadata(app_path!("/a (recovered).jpg")).await.unwrap().size,
        Some(4)
    );
}

/// A thousand held originals share one operation's allowance: the clock stands still but for
/// the waits, so it says exactly how long they took.
#[tokio::test(start_paused = true)]
async fn a_whole_operation_waits_no_longer_than_its_allowance() {
    let op = Op::new("put_back_allowance");
    let nas = Arc::new(InMemoryVolume::new("Nas"));
    let held = HeldVolume::over(&nas).holding_for_good("/aside");
    let began = tokio::time::Instant::now();
    for _ in 0..1_000 {
        let refused = put_back_on_volume(&op.state, &held, app_path!("/aside"), app_path!("/a.jpg")).await;
        assert!(refused.unwrap_err().is_in_use());
    }
    let waited = began.elapsed();
    assert!(
        waited > Duration::from_secs(1) && waited <= Duration::from_secs(4),
        "{waited:?}"
    );
}
