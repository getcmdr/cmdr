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
        let (reads, ends) = (self.clone(), self.clone());
        read_for_paste(
            move || {
                Ok(ClipboardFiles {
                    paths: reads.held(),
                    marked_cut: false,
                    write_count: Some(reads.writes()),
                })
            },
            move |was, left| {
                if was.write_count == Some(ends.writes()) {
                    match left {
                        CutLeft::Files(rest) if !rest.is_empty() => {
                            ends.write(rest.clone());
                            clipboard::leave_cut(rest, Some(ends.writes()));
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
async fn move_read(read: &ClipboardReadResult, to: &Path, meanwhile: impl FnOnce()) {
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
            conflict_resolution: ConflictResolution::Skip,
            ..VolumeCopyConfig::default()
        }),
        Initiator::User,
    )
    .await
    .expect("the move starts");
    wait_until_async(SETTLE_BUDGET, "the move settles", || {
        !events.settled.lock_ignore_poison().is_empty()
    })
    .await;
    meanwhile();
    assert_eq!(clipboard::get_cut_state(), None, "the running move took the cut over");
    let operation_id = OperationId::from_wire(started.operation_id.as_str());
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
    move_read(&read, &to, || std::fs::write(&cut[1], b"new").expect("a newcomer")).await;
    board.cut_ended().await;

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
    ledger.note_read(&[decomposed.to_string()], Some(()));
    assert_eq!(ledger.claim(&operation_id, &sources), Claimed::Pending);

    ledger.note_gone(&operation_id, composed);
    let (_, end) = ledger.settle(&operation_id, MoveEnding::LeftSome).expect("claimed");
    let CutEnd::Stopped { gone } = &end else {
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
    clipboard::cut_paste::note_read(&[native.wire().into_owned()], Some(Box::new(|_| {})));
    assert!(clipboard::cut_paste::claim_for_operation(
        &OperationId::from_wire("op-respelled-state"),
        &[composed]
    ));
    assert_eq!(clipboard::get_cut_state(), None);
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
            |_, _| {},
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
        |_, _| {},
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
            |_, _| {},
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
