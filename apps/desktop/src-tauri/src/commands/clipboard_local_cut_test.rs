//! What a stopped or finished move leaves of a cut of local files, through the command bodies: a
//! clipboard in memory stands in for the OS one, and the app's own engine moves the files.
//!
//! The clipboard here is macOS's: it has no cut mark, so the cut is Cmdr's own state.

use super::*;
use crate::clipboard::cut_paste::MoveEnding;
use crate::commands::file_system::volume_copy::move_between_volumes_on;
use crate::operations_host::app_engine;
use crate::test_support::{AppTestDir, wait_until_async};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_operation_log::types::{Initiator, OperationId};
use cmdr_operations::host::EngineEvents as _;
use cmdr_operations::testing::CollectorEventSink;
use cmdr_operations::{ConflictResolution, OperationEventSink, VolumeCopyConfig};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const SETTLE_BUDGET: Duration = Duration::from_secs(5);

/// The cut state and the cut ledger are one per process: cells take turns.
static TURN: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// A clipboard of file paths that counts its writes.
#[derive(Clone, Default)]
struct Pasteboard {
    /// The paths, and how many writes it has seen.
    held: Arc<Mutex<(Vec<PathBuf>, isize)>>,
    /// How many cuts' ends reached it.
    ends: Arc<AtomicUsize>,
    /// The moves the windows were told left a rest here.
    told: Arc<Mutex<Vec<OperationId>>>,
}

impl Pasteboard {
    fn write(&self, paths: Vec<PathBuf>) {
        let mut held = self.held.lock_ignore_poison();
        *held = (paths, held.1 + 1);
    }

    fn cut(&self, paths: &[PathBuf]) {
        self.write(paths.to_vec());
        clipboard::set_cut_state(paths.to_vec(), Some(self.writes()));
    }

    fn held(&self) -> Vec<PathBuf> {
        self.held.lock_ignore_poison().0.clone()
    }

    fn writes(&self) -> isize {
        self.held.lock_ignore_poison().1
    }

    async fn cut_ended(&self) {
        wait_until_async(SETTLE_BUDGET, "the cut's end reaches the clipboard", || {
            self.ends.load(Ordering::SeqCst) == 1
        })
        .await;
    }

    /// ⌘V's read, ended as `platform/macos.rs::end_cut` ends it.
    async fn paste_read(&self) -> ClipboardReadResult {
        let (reads, ends, told) = (self.clone(), self.clone(), Arc::clone(&self.told));
        read_for_paste(
            move || {
                Ok(ClipboardFiles {
                    paths: reads.held(),
                    marked_cut: false,
                    write_count: Some(reads.writes()),
                })
            },
            move |was, left, rest_is_on| {
                if was.write_count == Some(ends.writes()) {
                    match left {
                        CutLeft::Files(rest) if !rest.is_empty() => {
                            ends.write(rest.clone());
                            clipboard::leave_cut(rest, Some(ends.writes()));
                            rest_is_on();
                        }
                        CutLeft::Files(_) | CutLeft::UsedUp => {
                            ends.write(Vec::new());
                            clipboard::end_handed_over(&was.paths);
                        }
                    }
                } else {
                    clipboard::end_handed_over(&was.paths);
                }
                ends.ends.fetch_add(1, Ordering::SeqCst);
            },
            Box::new(move |operation_id| told.lock_ignore_poison().push(operation_id)),
        )
        .await
        .expect("a read")
    }
}

/// `names` as files in `from`, beside an empty `to`.
fn files(dir: &AppTestDir, names: &[&str]) -> (Vec<PathBuf>, PathBuf) {
    crate::test_support::ensure_scratch_root_volume();
    let native = dir.app_path().to_native_plain().expect("native");
    let (from, to) = (native.join("from"), native.join("to"));
    for folder in [&from, &to] {
        std::fs::create_dir(folder).expect("a folder");
    }
    let paths = names.iter().map(|name| from.join(name)).collect::<Vec<_>>();
    for path in &paths {
        std::fs::write(path, b"mine").expect("a file");
    }
    (paths, to)
}

/// Moves what the paste read into `to`, waits for the end, runs `meanwhile`, and tells the ledger as
/// the app's sink does. A clash is skipped.
async fn move_read(read: &ClipboardReadResult, to: &Path, meanwhile: impl FnOnce()) -> OperationId {
    move_with(read, to, ConflictResolution::Skip, meanwhile).await
}

/// [`move_read`], canceled at its first clash.
async fn cancel_at_a_clash(read: &ClipboardReadResult, to: &Path, meanwhile: impl FnOnce()) -> OperationId {
    move_with(read, to, ConflictResolution::Stop, meanwhile).await
}

async fn move_with(
    read: &ClipboardReadResult,
    to: &Path,
    policy: ConflictResolution,
    meanwhile: impl FnOnce(),
) -> OperationId {
    let events = Arc::new(CollectorEventSink::new());
    let root = cmdr_fs::volume::root_volume_id_ref();
    let started = move_between_volumes_on(
        Ok(app_engine()),
        Arc::clone(&events) as Arc<dyn OperationEventSink>,
        root.clone(),
        read.paths.clone(),
        root.clone(),
        crate::test_support::native_app_path(to).wire().into_owned(),
        Some(VolumeCopyConfig {
            conflict_resolution: policy,
            ..VolumeCopyConfig::default()
        }),
        Initiator::User,
    )
    .await
    .expect("the move starts");
    let operation_id = OperationId::from_wire(started.operation_id.as_str());
    if policy == ConflictResolution::Stop {
        wait_until_async(SETTLE_BUDGET, "the clash is asked about", || {
            !events.conflicts.lock_ignore_poison().is_empty()
        })
        .await;
        app_engine().cancel_write_operation(&operation_id, false);
    }
    wait_until_async(SETTLE_BUDGET, "the move settles", || {
        !events.settled.lock_ignore_poison().is_empty()
    })
    .await;
    meanwhile();
    assert_eq!(clipboard::get_cut_state(), None, "the running move took the cut over");
    for item in events.source_items_done.lock_ignore_poison().iter() {
        if item.source_removed {
            clipboard::cut_paste::note_gone(&operation_id, &item.source_path);
        }
    }
    let moved_all = events
        .complete
        .lock_ignore_poison()
        .iter()
        .any(|done| done.files_skipped == 0);
    let ending = if moved_all {
        MoveEnding::TookEverything
    } else {
        MoveEnding::LeftSome
    };
    clipboard::cut_paste::settle_for_operation(&operation_id, ending);
    operation_id
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_skipped_file_stays_cut_and_a_newcomer_doesnt_join_it() {
    let _turn = TURN.lock().await;
    let dir = AppTestDir::new("clipboard_local_skip");
    let (cut, to) = files(&dir, &["a.txt", "b.txt", "c.txt"]);
    for name in ["a.txt", "c.txt"] {
        std::fs::write(to.join(name), b"theirs").expect("a clash");
    }
    let board = Pasteboard::default();
    board.cut(&cut);

    let read = board.paste_read().await;
    assert!(read.is_cut);
    let moved = move_read(&read, &to, || std::fs::write(&cut[1], b"new").expect("a newcomer")).await;
    board.cut_ended().await;
    assert_eq!(*board.told.lock_ignore_poison(), [moved]);

    let rest = vec![cut[0].clone(), cut[2].clone()];
    assert_eq!(board.held(), rest);
    assert!(board.paste_read().await.is_cut, "the rest still moves");
}

/// ⌘V again after a move that took everything finds nothing, and a file that has an old name since
/// stays where it is.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cut_that_moved_everything_is_used_up() {
    let _turn = TURN.lock().await;
    let dir = AppTestDir::new("clipboard_local_all");
    let (cut, to) = files(&dir, &["a.txt", "b.txt"]);
    let board = Pasteboard::default();
    board.cut(&cut);

    let read = board.paste_read().await;
    move_read(&read, &to, || std::fs::write(&cut[0], b"new").expect("a newcomer")).await;
    board.cut_ended().await;

    assert!(board.told.lock_ignore_poison().is_empty(), "there's no rest");
    let next = board.paste_read().await;
    assert!(next.paths.is_empty() && !next.is_cut);
}

/// The person copied the very same files while the move ran: that copy stays a copy.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_newer_copy_of_the_same_files_stays_a_copy() {
    let _turn = TURN.lock().await;
    let dir = AppTestDir::new("clipboard_local_newer");
    let (cut, to) = files(&dir, &["a.txt", "b.txt"]);
    std::fs::write(to.join("a.txt"), b"theirs").expect("a clash");
    let board = Pasteboard::default();
    board.cut(&cut);
    let read = board.paste_read().await;
    move_read(&read, &to, || board.write(cut.clone())).await;
    board.cut_ended().await;
    assert_eq!(board.held(), cut);
    assert!(board.told.lock_ignore_poison().is_empty(), "the clipboard moved on");
    assert!(!board.paste_read().await.is_cut);
}

/// A paste from a share asks how the server spells an accented name (`stored_spellings`), so the move
/// can name `é` composed where the clipboard has it decomposed. ❗ It's that cut's move all the same:
/// unclaimed, the cut would stay armed on files that are gone.
#[test]
fn a_move_that_spells_the_cut_another_way_still_takes_it_over() {
    use crate::clipboard::cut_paste::{Claimed, CutEnd, CutPastes};

    let (decomposed, composed) = if cfg!(windows) {
        ("C:/share/Cafe\u{301}.txt", "C:/share/Caf\u{e9}.txt")
    } else {
        ("/share/Cafe\u{301}.txt", "/share/Caf\u{e9}.txt")
    };
    let operation_id = OperationId::from_wire("op-respelled");
    let sources = [cmdr_fs::app_path::AppPathBuf::from_wire(composed).expect("an app path")];
    let mut ledger = CutPastes::default();
    ledger.note_read(&[decomposed.to_string()], Some(()), None);
    assert_eq!(ledger.claim(&operation_id, &sources), Claimed::Pending);

    ledger.note_gone(&operation_id, composed);
    let (_, end) = ledger.settle(&operation_id, MoveEnding::LeftSome).expect("claimed");
    let CutEnd::Stopped { gone, .. } = &end else {
        panic!("{end:?}");
    };
    assert_eq!(gone.len(), 1);
    let native = PathBuf::from("/nowhere/Cafe\u{301}.txt");
    assert_eq!(
        clipboard_rest::of_local(vec![native], &[decomposed.to_string()], end),
        CutLeft::Files(Vec::new()),
        "the move took it, however it spelled it"
    );
}

/// The cut state goes with that claim too, or a second ⌘V would move whatever has the name by then.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_respelled_move_leaves_no_cut_state() {
    let _turn = TURN.lock().await;
    let native = cmdr_fs::app_path::AppPathBuf::from_wire(if cfg!(windows) {
        "C:/share/Cafe\u{301}.txt"
    } else {
        "/share/Cafe\u{301}.txt"
    })
    .expect("an app path");
    let composed =
        cmdr_fs::app_path::AppPathBuf::from_wire(&cmdr_fs::name_fold::composed(&native.wire())).expect("an app path");
    let paths = vec![native.to_native_plain().expect("native")];
    clipboard::set_cut_state(paths, None);
    clipboard::cut_paste::note_read(&[native.wire().into_owned()], Some(Box::new(|_, _| {})), None);
    assert!(clipboard::cut_paste::claim_for_operation(
        &OperationId::from_wire("op-respelled-state"),
        &[composed]
    ));
    assert_eq!(clipboard::get_cut_state(), None);
}

/// A move that took nothing left the cut what it was, so there's no "rest" to speak of.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_that_took_nothing_leaves_no_rest_to_tell_of() {
    let _turn = TURN.lock().await;
    let dir = AppTestDir::new("clipboard_local_none");
    let (cut, to) = files(&dir, &["a.txt", "b.txt"]);
    for name in ["a.txt", "b.txt"] {
        std::fs::write(to.join(name), b"theirs").expect("a clash");
    }
    let board = Pasteboard::default();
    board.cut(&cut);
    let read = board.paste_read().await;
    move_read(&read, &to, || ()).await;
    board.cut_ended().await;
    assert_eq!(board.held(), cut);
    assert!(board.told.lock_ignore_poison().is_empty());
}

/// An operation other than the paste's own moved or deleted `path`, as the app's sink reports it.
fn took(operation_id: &OperationId, path: &Path) {
    clipboard::cut_paste::note_gone(operation_id, &crate::test_support::native_app_path(path).wire());
}

/// ⌘X in Cmdr, then ⌘C on the very same files in Finder: the newest press wins.
#[tokio::test]
async fn a_newer_write_of_the_same_files_pastes_as_a_copy() {
    let _turn = TURN.lock().await;
    let dir = AppTestDir::new("clipboard_local_finder");
    let (cut, _to) = files(&dir, &["a.txt", "b.txt"]);
    let board = Pasteboard::default();
    board.cut(&cut);
    assert!(board.paste_read().await.is_cut, "right after, it moves");

    board.write(cut.clone());
    let read = board.paste_read().await;
    assert_eq!(read.paths.len(), 2);
    assert!(!read.is_cut);
    assert_eq!(clipboard::get_cut_state(), None, "the cut is over");
}

/// Windows' clipboard has a cut mark of its own, so the same paths without it are somebody's copy.
#[tokio::test]
async fn the_same_files_without_a_cut_mark_paste_as_a_copy() {
    let _turn = TURN.lock().await;
    let dir = AppTestDir::new("clipboard_local_explorer");
    let (cut, _to) = files(&dir, &["a.txt"]);
    for marked_cut in [true, false] {
        clipboard::set_cut_state(cut.clone(), None);
        let paths = cut.clone();
        let read = read_for_paste(
            move || {
                Ok(ClipboardFiles {
                    paths,
                    marked_cut,
                    write_count: None,
                })
            },
            |_, _, _| {},
            Box::new(|_| {}),
        )
        .await
        .expect("a read");
        assert_eq!(read.is_cut, marked_cut);
    }
}

/// F6 or F8 on a cut file, then a newcomer under its old name: ⌘V moves only the others.
#[tokio::test]
async fn a_file_another_operation_took_is_off_the_cut() {
    let _turn = TURN.lock().await;
    let dir = AppTestDir::new("clipboard_local_f6");
    let (cut, _to) = files(&dir, &["a.txt", "b.txt"]);
    let board = Pasteboard::default();
    board.cut(&cut);
    let f6 = OperationId::from_wire("op-f6-one");
    took(&f6, &cut[0]);
    clipboard::cut_paste::settle_for_operation(&f6, MoveEnding::TookEverything);

    let read = board.paste_read().await;
    assert_eq!(read.paths, [crate::test_support::native_app_path(&cut[1]).wire()]);
    assert!(read.is_cut);
}

/// The folder they were cut in went, and another one has its name: none of its files is the cut's. The
/// cut is over then.
#[tokio::test]
async fn a_cut_whose_folder_was_deleted_takes_nothing() {
    let _turn = TURN.lock().await;
    let dir = AppTestDir::new("clipboard_local_f8");
    let (cut, _to) = files(&dir, &["a.txt", "b.txt"]);
    let board = Pasteboard::default();
    board.cut(&cut);
    let f8 = OperationId::from_wire("op-f8-folder");
    took(&f8, cut[0].parent().expect("a folder"));
    clipboard::cut_paste::settle_for_operation(&f8, MoveEnding::TookEverything);

    let read = board.paste_read().await;
    assert!(read.paths.is_empty() && !read.is_cut);
    assert!(board.held().is_empty(), "nothing is left on the clipboard");
}

/// An F6 canceled with everything put back leaves the cut as it was.
#[tokio::test]
async fn a_file_put_back_is_on_the_cut_again() {
    let _turn = TURN.lock().await;
    let dir = AppTestDir::new("clipboard_local_put_back");
    let (cut, _to) = files(&dir, &["a.txt", "b.txt"]);
    let board = Pasteboard::default();
    board.cut(&cut);
    let f6 = OperationId::from_wire("op-f6-back");
    took(&f6, &cut[0]);
    assert_eq!(board.paste_read().await.paths.len(), 1, "gone while it runs");
    clipboard::cut_paste::settle_for_operation(&f6, MoveEnding::PutBack);
    assert_eq!(board.paste_read().await.paths.len(), 2);
}

/// Retry in the error dialog moves what the paste's own move left, before or after that is back on the
/// clipboard.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_retry_takes_its_files_off_the_rest_of_the_cut() {
    let _turn = TURN.lock().await;
    for retry_first in [true, false] {
        let dir = AppTestDir::new("clipboard_local_retry");
        let (cut, to) = files(&dir, &["a.txt", "b.txt", "c.txt"]);
        for name in ["a.txt", "c.txt"] {
            std::fs::write(to.join(name), b"theirs").expect("a clash");
        }
        let board = Pasteboard::default();
        board.cut(&cut);
        let read = board.paste_read().await;
        let retry = OperationId::from_wire(if retry_first { "op-retry-early" } else { "op-retry-late" });
        move_read(&read, &to, || {
            if retry_first {
                took(&retry, &cut[0]);
            }
        })
        .await;
        board.cut_ended().await;
        if !retry_first {
            took(&retry, &cut[0]);
        }
        clipboard::cut_paste::settle_for_operation(&retry, MoveEnding::TookEverything);

        let next = board.paste_read().await;
        assert_eq!(
            next.paths,
            [crate::test_support::native_app_path(&cut[2]).wire()],
            "retry_first: {retry_first}"
        );
        assert!(next.is_cut);
    }
}

/// F2 and a single trash report no sources, so their commands say it.
#[tokio::test]
async fn a_renamed_file_is_off_the_cut() {
    let _turn = TURN.lock().await;
    crate::test_support::ensure_system_drive_root_volume();
    let dir = crate::test_support::TestDir::on_system_drive("clipboard_local_f2");
    let cut = vec![dir.join("a.txt"), dir.join("b.txt")];
    for path in &cut {
        std::fs::write(path, b"mine").expect("a file");
    }
    let board = Pasteboard::default();
    board.cut(&cut);
    crate::commands::rename::rename_file_replying(
        crate::test_support::native_app_path(&cut[0]).wire().into_owned(),
        "z.txt".to_string(),
        false,
        None,
        Initiator::User,
        |_| {},
    )
    .await
    .expect("renamed");
    std::fs::write(&cut[0], b"new").expect("a newcomer");

    let read = board.paste_read().await;
    assert_eq!(read.paths, [crate::test_support::native_app_path(&cut[1]).wire()]);
    assert!(read.is_cut);
}

/// An agent's rename goes through the engine alone, past the window's command.
#[tokio::test]
async fn a_file_an_agent_renamed_is_off_the_cut() {
    let _turn = TURN.lock().await;
    let dir = AppTestDir::new("clipboard_local_agent");
    let (cut, _to) = files(&dir, &["a.txt", "b.txt"]);
    let board = Pasteboard::default();
    board.cut(&cut);
    app_engine()
        .rename_managed_as(
            cmdr_operation_log::new_operation_id(),
            crate::test_support::native_app_path(&cut[0]),
            cmdr_operations::RenameTarget::edited_name("z.txt".to_string()),
            false,
            cmdr_fs::volume::root_volume_id_ref().clone(),
            Initiator::Agent,
        )
        .await
        .expect("renamed");
    std::fs::write(&cut[0], b"new").expect("a newcomer");

    let read = board.paste_read().await;
    assert_eq!(read.paths, [crate::test_support::native_app_path(&cut[1]).wire()]);
    assert!(read.is_cut);
}

/// An undo reports each place it empties as the engine's fact.
#[tokio::test]
async fn a_file_an_undo_took_back_is_off_the_cut() {
    let _turn = TURN.lock().await;
    let dir = AppTestDir::new("clipboard_local_undo");
    let (cut, _to) = files(&dir, &["a.txt", "b.txt"]);
    let board = Pasteboard::default();
    board.cut(&cut);
    let place = crate::test_support::native_app_path(&cut[0]);
    crate::host_wiring::operations::events::TauriEngineEvents::new(None).item_left(&place);
    let read = board.paste_read().await;
    assert_eq!(read.paths, [crate::test_support::native_app_path(&cut[1]).wire()]);
}

/// Windows: the clipboard moved on from a cut that lost a file, so another app's cut of a newcomer with
/// that name isn't Cmdr's cut any more.
#[tokio::test]
async fn a_cut_that_lost_files_ends_once_the_clipboard_moved_on() {
    let _turn = TURN.lock().await;
    let dir = AppTestDir::new("clipboard_local_shrunk");
    let (cut, _to) = files(&dir, &["a.txt"]);
    clipboard::set_cut_state(cut.clone(), None);
    clipboard::end_shrunk(&cut);
    assert!(clipboard::get_cut_state().is_some(), "a whole cut stays");
    clipboard::cut_paste::note_left_for_good(&crate::test_support::native_app_path(&cut[0]).wire());
    clipboard::end_shrunk(&cut);

    let explorers = cut.clone();
    let read = read_for_paste(
        move || {
            Ok(ClipboardFiles {
                paths: explorers,
                marked_cut: true,
                write_count: None,
            })
        },
        |_, _, _| {},
        Box::new(|_| {}),
    )
    .await
    .expect("a read");
    assert!(read.is_cut && read.paths.len() == 1, "Explorer's cut moves");
}

/// Windows: Cmdr takes a file off the clipboard's cut right after ⌘V read it. The paste reads again, and
/// leaves the newcomer under that file's name alone.
#[tokio::test]
async fn a_cut_rewritten_while_a_paste_reads_it_is_read_again() {
    let _turn = TURN.lock().await;
    for names in [&["a.txt", "b.txt"][..], &["a.txt"]] {
        let dir = AppTestDir::new("clipboard_local_reread");
        let (cut, _to) = files(&dir, names);
        clipboard::set_cut_state(cut.clone(), None);
        clipboard::cut_paste::note_left_for_good(&crate::test_support::native_app_path(&cut[0]).wire());

        let board = Pasteboard::default();
        board.write(cut.clone());
        let (was, rest) = (cut.clone(), cut[1..].to_vec());
        let read = read_for_paste(
            move || {
                let paths = board.held();
                if paths == was {
                    // As `platform/windows.rs::shrink_cut` does.
                    board.write(rest.clone());
                    if !rest.is_empty() {
                        clipboard::leave_cut(rest, None);
                    }
                    clipboard::end_shrunk(&was);
                }
                Ok(ClipboardFiles {
                    marked_cut: !paths.is_empty(),
                    paths,
                    write_count: None,
                })
            },
            |_, _, _| {},
            Box::new(|_| {}),
        )
        .await
        .expect("a read");

        let left: Vec<String> = cut[1..]
            .iter()
            .map(|path| crate::test_support::native_app_path(path).wire().into_owned())
            .collect();
        assert_eq!(read.paths, left);
        assert_eq!(read.is_cut, !left.is_empty());
        assert_eq!(
            clipboard::get_cut_state(),
            (!left.is_empty()).then(|| cut[1..].to_vec())
        );
    }
}

/// Cancel, "Paste again to move the rest.", ⌘V: it moves exactly the rest, and ❌ never a file that has a
/// moved one's name since.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pasting_again_after_a_cancel_moves_exactly_the_rest() {
    let _turn = TURN.lock().await;
    let dir = AppTestDir::new("clipboard_local_again");
    let (cut, to) = files(&dir, &["a.txt", "b.txt", "c.txt"]);
    std::fs::write(to.join("b.txt"), b"theirs").expect("a clash");
    let board = Pasteboard::default();
    board.cut(&cut);
    let read = board.paste_read().await;
    let canceled = cancel_at_a_clash(&read, &to, || std::fs::write(&cut[0], b"new").expect("a newcomer")).await;
    board.cut_ended().await;
    assert_eq!(
        *board.told.lock_ignore_poison(),
        [canceled],
        "it says so, once, for that move"
    );

    std::fs::remove_file(to.join("b.txt")).expect("the clash goes");
    let again = board.paste_read().await;
    assert!(again.is_cut, "it moves, and nothing asks");
    let rest: Vec<String> = cut[1..]
        .iter()
        .map(|path| crate::test_support::native_app_path(path).wire().into_owned())
        .collect();
    assert_eq!(again.paths, rest);
    move_read(&again, &to, || ()).await;
    wait_until_async(SETTLE_BUDGET, "the cut is used up", || board.held().is_empty()).await;
    assert_eq!(std::fs::read(&cut[0]).expect("the newcomer stays"), b"new");
    for (path, name) in cut[1..].iter().zip(["b.txt", "c.txt"]) {
        assert!(!path.exists());
        assert_eq!(std::fs::read(to.join(name)).expect("moved"), b"mine");
    }
    assert_eq!(board.told.lock_ignore_poison().len(), 1, "the second left no rest");
}

/// Another operation took the whole rest before it was back on the clipboard. Whatever has those names now
/// isn't the cut's, so pasting again moves nothing, and nobody says it would.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rest_another_operation_took_isnt_spoken_of() {
    let _turn = TURN.lock().await;
    for took_all in [true, false] {
        let dir = AppTestDir::new("clipboard_local_no_rest");
        let (cut, to) = files(&dir, &["a.txt", "b.txt", "c.txt"]);
        for name in ["b.txt", "c.txt"] {
            std::fs::write(to.join(name), b"theirs").expect("a clash");
        }
        let board = Pasteboard::default();
        board.cut(&cut);
        let read = board.paste_read().await;
        let f6 = OperationId::from_wire(if took_all { "op-f6-rest" } else { "op-f6-half" });
        let taken = if took_all { &cut[1..] } else { &cut[1..2] };
        move_read(&read, &to, || {
            for path in taken {
                took(&f6, path);
                std::fs::write(path, b"new").expect("a newcomer");
            }
        })
        .await;
        board.cut_ended().await;
        clipboard::cut_paste::settle_for_operation(&f6, MoveEnding::TookEverything);

        assert_eq!(board.told.lock_ignore_poison().is_empty(), took_all);
        let again = board.paste_read().await;
        assert_eq!(again.is_cut, !took_all, "as it was told");
        assert_eq!(again.paths.len(), if took_all { 0 } else { 1 });
    }
}

/// Cmdr's cut is over once its move ended, with everything moved or with a newer copy on the clipboard. ❗ Files
/// that have the old names later are another app's to cut (Windows' mark), and that cut moves them all.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cut_that_ended_takes_nothing_off_another_apps_cut() {
    let _turn = TURN.lock().await;
    for newer_copy in [false, true] {
        let dir = AppTestDir::new("clipboard_local_ended");
        let (cut, to) = files(&dir, &["a.txt", "b.txt"]);
        let board = Pasteboard::default();
        board.cut(&cut);
        let read = board.paste_read().await;
        move_read(&read, &to, || {
            if newer_copy {
                board.write(vec![to.clone()]);
            }
        })
        .await;
        board.cut_ended().await;
        for path in &cut {
            std::fs::write(path, b"new").expect("a newcomer");
        }

        let explorers = cut.clone();
        let read = read_for_paste(
            move || {
                Ok(ClipboardFiles {
                    paths: explorers,
                    marked_cut: true,
                    write_count: None,
                })
            },
            |_, _, _| {},
            Box::new(|_| {}),
        )
        .await
        .expect("a read");
        assert!(read.is_cut && read.paths.len() == 2, "newer_copy: {newer_copy}");
    }
}

/// Windows: another app held the clipboard when the move ended, so it still names the whole cut, marked.
/// ❗ What the move took is off it all the same: the next ⌘V moves the rest and leaves newcomers alone. Cmdr's
/// own cut and Explorer's alike.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cut_whose_end_couldnt_reach_the_clipboard_takes_no_newcomer() {
    let _turn = TURN.lock().await;
    for (cut_by_cmdr, took_all) in [(true, false), (true, true), (false, false), (false, true)] {
        let case = format!("cut_by_cmdr: {cut_by_cmdr}, took_all: {took_all}");
        let dir = AppTestDir::new("clipboard_local_busy");
        let (cut, to) = files(&dir, &["a.txt", "b.txt"]);
        if !took_all {
            std::fs::write(to.join("b.txt"), b"theirs").expect("a clash");
        }
        clipboard::clear_cut_state();
        if cut_by_cmdr {
            clipboard::set_cut_state(cut.clone(), None);
        }
        let ends = Arc::new(AtomicUsize::new(0));
        let marked = |ends: Arc<AtomicUsize>| {
            let paths = cut.clone();
            read_for_paste(
                move || {
                    Ok(ClipboardFiles {
                        paths,
                        marked_cut: true,
                        write_count: None,
                    })
                },
                move |was, left, _| {
                    // As `platform/windows.rs::end_cut` does when the clipboard stays busy.
                    let rest = match left {
                        CutLeft::Files(rest) => rest,
                        CutLeft::UsedUp => Vec::new(),
                    };
                    clipboard::keep_ended_cut(was.paths, &rest);
                    ends.fetch_add(1, Ordering::SeqCst);
                },
                Box::new(|_| {}),
            )
        };
        let read = marked(Arc::clone(&ends)).await.expect("a read");
        assert!(read.is_cut && read.paths.len() == 2, "{case}");
        move_read(&read, &to, || ()).await;
        wait_until_async(SETTLE_BUDGET, "the cut's end", || ends.load(Ordering::SeqCst) == 1).await;
        std::fs::write(&cut[0], b"new").expect("a newcomer");

        let again = marked(Arc::clone(&ends)).await.expect("a read");
        let rest: Vec<String> = cut[1..]
            .iter()
            .filter(|_| !took_all)
            .map(|path| crate::test_support::native_app_path(path).wire().into_owned())
            .collect();
        assert_eq!(again.paths, rest, "{case}");
        assert_eq!(again.is_cut, !took_all, "{case}");
    }
}

/// A newer cut came right after the rest was put back: the word is about the rest, ❌ never about that cut.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_newer_cut_isnt_taken_for_the_rest() {
    let _turn = TURN.lock().await;
    let rest = vec![PathBuf::from("/nowhere/b.txt"), PathBuf::from("/nowhere/c.txt")];
    clipboard::set_cut_state(rest.clone(), Some(1));
    assert!(clipboard::cut_waits(&rest));
    clipboard::set_cut_state(rest[1..].to_vec(), Some(2));
    assert!(clipboard::cut_waits(&rest), "an F6 took one of them");
    clipboard::set_cut_state(vec![PathBuf::from("/nowhere/other.txt")], Some(3));
    assert!(!clipboard::cut_waits(&rest));
}

#[path = "clipboard_paste_again_test.rs"]
pub(super) mod clipboard_paste_again_test;
