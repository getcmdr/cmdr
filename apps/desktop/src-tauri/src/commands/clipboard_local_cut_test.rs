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
        clipboard::set_cut_state(paths.to_vec());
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
                        CutLeft::Files(rest) if !rest.is_empty() => ends.cut(&rest),
                        CutLeft::Files(_) | CutLeft::UsedUp => ends.write(Vec::new()),
                    }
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
