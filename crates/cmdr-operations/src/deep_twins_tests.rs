//! A folder holding two files under one listed name, two levels below what the person picked
//! (#2283). Whatever no path reaches stays where it is, the operation goes on with the rest, and
//! the completion says which item stayed and why.
//!
//! The mount is played (`cmdr_fs::testing::PlayedTwin`), so each engine meets it on every OS. The
//! real thing: `mounted_twins_test.rs`. The starts' own refusals: `twin_names_tests.rs`.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::app_path::{AppPathBuf, PathArithmetic as _};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::os_junk_files::OsJunkFiles;
use cmdr_fs::testing::{PlayedTwin, TestDir, wait_until_async};
use cmdr_fs::volume::{InMemoryVolume, Volume};
use cmdr_operation_log::types::{Initiator, OperationId};

use crate::event_sinks::{CollectorEventSink, CollectorScanPreviewSink};
use crate::testing::{TestOperationLog, TestOperations, app_path_buf, app_path_of};
use crate::transfer::move_op::test_support::run_cross_fs_move;
use crate::types::{
    ConflictResolution, ScanPreviewPurpose, VolumeCopyConfig, WriteCompleteEvent, WriteOperationConfig,
    WriteOperationError,
};

/// What the mount lists for a server's `café.txt`, in either form.
const ROW: &str = "cafe\u{301}.txt";
/// What the mount lists for a server's folder `café`, in either form.
const FOLDER_ROW: &str = "cafe\u{301}";
/// The disk's name for the file (or folder) only its listing shows.
const HIDDEN: &str = "the-other-one";

/// The longest a completion may take before the test gives up: a cap, ❌ never a measure.
const PATIENCE: Duration = Duration::from_secs(60);

/// `share/letters/old/`, holding `plain.txt` and what the cell adds, beside an empty `out/`.
struct Share {
    engine: TestOperations,
    twins: Vec<PlayedTwin>,
    root: TestDir,
}

impl Share {
    fn new(label: &str) -> Self {
        let root = TestDir::new(label);
        std::fs::create_dir_all(root.join("share/letters/old")).expect("the share");
        std::fs::create_dir_all(root.join("out")).expect("another folder");
        std::fs::write(root.join("share/letters/old/plain.txt"), b"plain").expect("a file");
        let engine = TestOperations::new();
        engine.register_local_root();
        Self {
            engine,
            twins: Vec::new(),
            root,
        }
    }

    /// Two files under one name in `letters/old`.
    fn twins(label: &str) -> Self {
        let mut share = Self::new(label);
        std::fs::write(share.old().join(ROW), b"composed").expect("the reachable one");
        share.hide(&share.old(), ROW);
        share
    }

    /// Two folders under one name in `letters/old`, each with a file.
    fn twin_folders(label: &str) -> Self {
        let mut share = Self::new(label);
        for folder in [FOLDER_ROW, HIDDEN] {
            std::fs::create_dir(share.old().join(folder)).expect("a folder");
            std::fs::write(share.old().join(folder).join("inside.txt"), folder).expect("a file");
        }
        share.twins.push(PlayedTwin::of(&share.old(), HIDDEN, FOLDER_ROW));
        share
    }

    /// One file no lookup finds in `letters/old`.
    fn unreachable(label: &str) -> Self {
        let mut share = Self::new(label);
        share.hide(&share.old(), ROW);
        share
    }

    /// Puts a file in `dir` that lists as `row` and no lookup reaches.
    fn hide(&mut self, dir: &Path, row: &str) {
        std::fs::write(dir.join(HIDDEN), b"decomposed").expect("the other one");
        self.twins.push(PlayedTwin::of(dir, HIDDEN, row));
    }

    fn old(&self) -> PathBuf {
        self.root.join("share/letters/old")
    }

    fn picked(&self) -> PathBuf {
        self.root.join("share/letters")
    }

    fn out(&self) -> PathBuf {
        self.root.join("out")
    }

    /// The file only the listing shows is where it was, untouched.
    fn assert_the_other_one_stayed(&self) {
        let other = std::fs::read(self.old().join(HIDDEN)).expect("the other file is still there");
        assert_eq!(other, b"decomposed");
    }
}

/// Every name really in `dir`, sorted, a played one under its own.
fn really_in(dir: &Path) -> Vec<String> {
    #[allow(
        clippy::disallowed_methods,
        reason = "past the played listing, on a test's own folder"
    )]
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .expect("the folder")
        .map(|entry| entry.expect("an entry").file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// The completion's word about what stayed: how many of each kind, and how many moved folders are
/// still in their old place. Each kind is one `row`, in the folder `old`.
fn assert_says(events: &CollectorEventSink, row: &str, unreached: u32, taken: u32, folders_kept: u32) {
    let complete = completed(events);
    let said = complete.out_of_reach.expect("it says what stayed");
    assert_eq!(said.skipped_files, complete.files_skipped, "each skip is one of these");
    for (items, expected) in [(said.unreached, unreached), (said.names_taken, taken)] {
        assert_eq!(items.as_ref().map_or(0, |items| items.item_count), expected);
        for item in items.into_iter().flat_map(|items| items.named) {
            assert_eq!((item.name.as_str(), item.folder_name.as_str()), (row, "old"));
        }
    }
    assert_eq!(said.folders_kept, folders_kept);
}

fn completed(events: &CollectorEventSink) -> WriteCompleteEvent {
    if let Some(error) = events.errors.lock_ignore_poison().first() {
        panic!("it stopped: {:?}", error.error);
    }
    assert_eq!(events.conflicts.lock_ignore_poison().len(), 0, "nothing to ask about");
    events
        .complete
        .lock_ignore_poison()
        .first()
        .cloned()
        .expect("it completes")
}

async fn settled(events: &Arc<CollectorEventSink>) {
    let waiting = Arc::clone(events);
    wait_until_async(PATIENCE, "the operation settles", move || {
        !waiting.settled.lock_ignore_poison().is_empty()
    })
    .await;
}

#[test]
fn a_move_to_another_disk_takes_the_reachable_twin_once_and_leaves_the_other() {
    for resolution in [
        ConflictResolution::Rename,
        ConflictResolution::Overwrite,
        ConflictResolution::Skip,
    ] {
        let share = Share::twins("deep-twins-move");
        let events = run_cross_fs_move(&share.engine, &[share.picked()], &share.out(), resolution, "move-twins")
            .expect("the move completes");
        share.assert_the_other_one_stayed();
        assert_eq!(
            really_in(&share.out().join("letters/old")),
            [ROW, "plain.txt"],
            "{resolution:?}: each file once"
        );
        assert_eq!(really_in(&share.old()), [HIDDEN], "{resolution:?}");
        assert_says(&events, ROW, 1, 0, 1);
    }
}

#[test]
fn a_move_to_another_disk_goes_on_past_two_folders_under_one_name() {
    let share = Share::twin_folders("deep-twins-move-folders");
    let events = run_cross_fs_move(
        &share.engine,
        &[share.picked()],
        &share.out(),
        ConflictResolution::Stop,
        "move-twin-folders",
    )
    .expect("the move completes");
    assert_eq!(really_in(&share.old()), [HIDDEN], "the other folder stays, whole");
    assert_eq!(really_in(&share.old().join(HIDDEN)), ["inside.txt"]);
    let moved = share.out().join("letters/old").join(FOLDER_ROW).join("inside.txt");
    assert_eq!(std::fs::read_to_string(moved).expect("it moved"), FOLDER_ROW);
    assert_says(&events, FOLDER_ROW, 1, 0, 1);
}

#[test]
fn a_move_to_another_disk_goes_on_past_a_file_no_lookup_finds() {
    let share = Share::unreachable("deep-twins-move-unreachable");
    let events = run_cross_fs_move(
        &share.engine,
        &[share.picked()],
        &share.out(),
        ConflictResolution::Stop,
        "move-unreachable",
    )
    .expect("the move completes");
    share.assert_the_other_one_stayed();
    assert_eq!(really_in(&share.out().join("letters/old")), ["plain.txt"]);
    assert_eq!(really_in(&share.old()), [HIDDEN]);
    assert_says(&events, ROW, 1, 0, 1);
}

/// A move on the same share that merges: `out/` already holds a `letters/old`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_merging_move_on_the_same_share_goes_on_past_a_pair() {
    for resolution in [
        ConflictResolution::Rename,
        ConflictResolution::Overwrite,
        ConflictResolution::Skip,
    ] {
        let share = Share::twins("deep-twins-move-merge");
        std::fs::create_dir_all(share.out().join("letters/old")).expect("a folder to merge into");
        let events = share.move_picked("root", "root", &share.out(), resolution).await;
        share.assert_the_other_one_stayed();
        assert_eq!(really_in(&share.old()), [HIDDEN], "{resolution:?}");
        assert_eq!(
            really_in(&share.out().join("letters/old")),
            [ROW, "plain.txt"],
            "{resolution:?}"
        );
        assert_says(&events, ROW, 1, 0, 1);
    }
}

/// The same, where the folder it merges into holds a look-alike no lookup finds.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_merging_move_adds_no_look_alike() {
    let mut share = Share::new("deep-twins-move-into");
    std::fs::write(share.old().join(ROW), b"incoming").expect("a file to bring");
    let into = share.out().join("letters/old");
    std::fs::create_dir_all(&into).expect("a folder to merge into");
    share.hide(&into, ROW);
    let events = share
        .move_picked("root", "root", &share.out(), ConflictResolution::Overwrite)
        .await;
    assert_eq!(really_in(&into), ["plain.txt", HIDDEN], "no second one beside it");
    assert_eq!(really_in(&share.old()), [ROW], "what didn't move stayed");
    assert_says(&events, ROW, 0, 1, 1);
}

/// The staged move's last step merges too.
#[test]
fn a_move_from_another_disk_adds_no_look_alike() {
    let mut share = Share::new("deep-twins-move-staged-into");
    std::fs::write(share.old().join(ROW), b"incoming").expect("a file to bring");
    let into = share.out().join("letters/old");
    std::fs::create_dir_all(&into).expect("a folder to merge into");
    share.hide(&into, ROW);
    let events = run_cross_fs_move(
        &share.engine,
        &[share.picked()],
        &share.out(),
        ConflictResolution::Overwrite,
        "move-staged-into",
    )
    .expect("the move completes");
    assert_eq!(really_in(&into), ["plain.txt", HIDDEN], "no second one beside it");
    assert_eq!(std::fs::read(share.old().join(ROW)).expect("it stayed"), b"incoming");
    assert_says(&events, ROW, 0, 1, 1);
}

/// A folder left out whole stays with every file it holds, and each is one of the skips the
/// warning answers for, ❌ never one that was "already there".
#[test]
fn a_folder_left_out_of_a_move_from_another_disk_counts_each_file_in_it() {
    let mut share = Share::new("deep-twins-move-staged-folder");
    let folder = share.old().join(FOLDER_ROW);
    std::fs::create_dir(&folder).expect("a folder to bring");
    for name in ["one.txt", "two.txt"] {
        std::fs::write(folder.join(name), name).expect("a file in it");
    }
    let into = share.out().join("letters/old");
    std::fs::create_dir_all(&into).expect("a folder to merge into");
    share.hide(&into, FOLDER_ROW);
    let events = run_cross_fs_move(
        &share.engine,
        &[share.picked()],
        &share.out(),
        ConflictResolution::Overwrite,
        "move-staged-folder",
    )
    .expect("the move completes");
    assert_eq!(really_in(&into), ["plain.txt", HIDDEN], "no second one beside it");
    assert_eq!(really_in(&folder), ["one.txt", "two.txt"], "it stayed whole");
    assert_says(&events, FOLDER_ROW, 0, 1, 1);
    let complete = completed(&events);
    assert_eq!((complete.files_processed, complete.files_skipped), (3, 2), "one moved");
}

/// A merge on one drive that could take nothing: the folder is skipped, and "moved" comes to none.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_merging_move_that_takes_nothing_counts_nothing_as_moved() {
    let mut share = Share::unreachable("deep-twins-move-nothing");
    let into = share.out().join("letters/old");
    std::fs::create_dir_all(&into).expect("a folder to merge into");
    std::fs::write(into.join("plain.txt"), b"theirs").expect("a clash");
    let moved = share.out();
    let events = share
        .move_picked("root", "root", &moved, ConflictResolution::Skip)
        .await;
    let complete = completed(&events);
    assert_eq!((complete.files_processed, complete.files_skipped), (2, 2));
    let said = complete.out_of_reach.expect("it says what stayed");
    assert_eq!((said.skipped_files, said.folders_kept), (1, 1));
    assert_eq!(complete.top_level_skipped.expect("counted").folders, 0, "counted once");
    share.assert_the_other_one_stayed();
    share.twins.clear();
}

/// The staged tree is this move's own, so a row of it that no lookup finds is no look-alike: its
/// copy can't land, and an original whose copy didn't land is ❌ never removed.
#[test]
fn a_staged_copy_that_cannot_land_keeps_its_original() {
    let share = Share::new("deep-twins-move-staged-row");
    std::fs::write(share.old().join(HIDDEN), b"only copy").expect("a file to move");
    std::fs::create_dir_all(share.out().join("letters/old")).expect("a folder to merge into");
    let staging = format!("{}move-staged-row", cmdr_fs::staging::STAGING_DIR_PREFIX);
    let _row = PlayedTwin::of(&share.out().join(staging).join("letters/old"), HIDDEN, ROW);
    let moved = run_cross_fs_move(
        &share.engine,
        &[share.picked()],
        &share.out(),
        ConflictResolution::Overwrite,
        "move-staged-row",
    );
    // Where it couldn't land, ❌ not at the flush, which has nothing to sync for a chunked copy.
    let stopped = moved.err().expect("a copy that didn't land is no finished move");
    assert!(
        matches!(&stopped, WriteOperationError::SourceNotFound { path } if path.ends_with(ROW)),
        "{stopped:?}"
    );
    let original = std::fs::read(share.old().join(HIDDEN)).expect("the original is still there");
    assert_eq!(original, b"only copy");
}

/// A lookup the disk refuses for another reason says nothing about look-alikes: the merge stops with
/// that reason, as it does for any other item.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_merging_move_stops_at_an_item_it_could_not_ask_about() {
    let mut share = Share::new("deep-twins-move-refused");
    std::fs::create_dir_all(share.out().join("letters/old")).expect("a folder to merge into");
    // A name past what the file system takes, so its lookup is refused rather than answered.
    let refused = "\u{e9}".repeat(300);
    share.hide(&share.old(), &refused);
    let events = share
        .move_picked("root", "root", &share.out(), ConflictResolution::Overwrite)
        .await;
    share.assert_the_other_one_stayed();
    assert!(events.complete.lock_ignore_poison().is_empty(), "never done over it");
    let errors = events.errors.lock_ignore_poison();
    let error = &errors.first().expect("it says why").error;
    assert!(matches!(error, WriteOperationError::NameTooLong { .. }), "{error:?}");
}

/// A move of what an earlier one left finds nothing more to take, and says so again.
#[test]
fn a_second_move_leaves_the_other_twin_alone_too() {
    let share = Share::twins("deep-twins-move-again");
    for run in ["move-first", "move-second"] {
        let events = run_cross_fs_move(
            &share.engine,
            &[share.picked()],
            &share.out(),
            ConflictResolution::Overwrite,
            run,
        )
        .expect("the move completes");
        share.assert_the_other_one_stayed();
        assert_eq!(really_in(&share.old()), [HIDDEN], "{run}");
        let landed = std::fs::read(share.out().join("letters/old").join(ROW)).expect("it moved");
        assert_eq!(landed, b"composed", "{run}");
        assert_says(&events, ROW, 1, 0, 1);
    }
}

/// To another server: the volume engine reads the mount through its local volume.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_to_another_server_takes_the_reachable_twin_once_and_leaves_the_other() {
    for (label, share) in [
        ("two files", Share::twins("deep-twins-move-server")),
        (
            "one no lookup finds",
            Share::unreachable("deep-twins-move-server-alone"),
        ),
    ] {
        let server = share.server();
        let events = share
            .move_picked("root", "server", Path::new("/"), ConflictResolution::Rename)
            .await;
        share.assert_the_other_one_stayed();
        assert_eq!(really_in(&share.old()), [HIDDEN], "{label}");
        let mut landed: Vec<String> = server
            .list_directory(&app_path_buf("/letters/old"), None)
            .await
            .expect("it lists")
            .into_iter()
            .map(|entry| entry.name.wire().into_owned())
            .collect();
        landed.sort();
        let expected: &[&str] = if label == "two files" {
            &[ROW, "plain.txt"]
        } else {
            &["plain.txt"]
        };
        assert_eq!(landed, expected, "{label}");
        assert_says(&events, ROW, 1, 0, 1);
    }
}

/// An undo puts the file it took back beside the one that stayed, which is how they were.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_undone_move_puts_the_reachable_twin_back_beside_the_other() {
    let log = TestOperationLog::opened("deep-twins-undo");
    let mut share = Share::twins("deep-twins-move-undo");
    share.engine = TestOperations::journaling_into(&log);
    share.engine.register_local_root();
    let server = share.server();
    let events = share
        .move_picked("root", "server", Path::new("/"), ConflictResolution::Stop)
        .await;
    assert_eq!(really_in(&share.old()), [HIDDEN], "the move went");

    log.writer().flush_blocking().expect("the journal flushes");
    let id = OperationId::from_wire(&completed(&events).operation_id);
    let report = (share.engine)
        .undo_operations(&[id], Initiator::User, Arc::new(CollectorEventSink::new()))
        .await;
    assert_eq!(report.skipped, 0, "{report:?}");
    share.assert_the_other_one_stayed();
    let back = std::fs::read(share.old().join(ROW)).expect("it came back");
    assert_eq!(back, b"composed");
    assert_eq!(really_in(&share.old()), [ROW, "plain.txt", HIDDEN]);
    assert!(!server.exists(&app_path_buf(&format!("/letters/old/{ROW}"))).await);
}

/// The volume engine asks the disk about a row nothing could be read about, and ❌ only a name its
/// folder still lists is out of reach: one that vanished meanwhile is met as it always was.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_row_that_vanished_since_its_listing_is_no_look_alike() {
    let share = Share::unreachable("deep-twins-vanished-row");
    let host = cmdr_fs::volume::host::VolumeHost::detached();
    let volume = crate::local_disk::folder_volume("Share", share.root.join("share"), host);
    let row = |name: &str| {
        let path = app_path_of(&share.old().join(name));
        let name = path.file_name().expect("a name").to_owned();
        cmdr_fs::entry::FileEntry::new(name, path.clone(), false, false)
    };
    let mut rows = vec![row(ROW), row("gone-\u{e9}.txt")];
    let state = share.engine.new_state();
    let unreached = crate::transfer::volume::take_out_unreached(&state, &volume, &mut rows).await;
    assert_eq!(unreached.len(), 1);
    let left: Vec<_> = rows.iter().map(|row| row.name.wire().into_owned()).collect();
    assert_eq!(left, ["gone-\u{e9}.txt"]);
}

/// A share that also hides a link back up its own path (#2224): both stay out, each counted once,
/// and only the pair is among what no path reaches.
#[test]
fn a_link_back_up_and_a_pair_each_count_as_one_skip() {
    use cmdr_fs::testing::{FolderIds, hide_links_under, skip_without_symlinks};
    if skip_without_symlinks() {
        return;
    }
    for copies in [true, false] {
        let dir = crate::hidden_loop_tests::share("deep-twins-and-a-loop");
        let sub = dir.join("album/sub");
        std::fs::write(sub.join(ROW), b"composed").expect("the reachable one");
        std::fs::write(sub.join(HIDDEN), b"decomposed").expect("the other one");
        let _twin = PlayedTwin::of(&sub, HIDDEN, ROW);
        let _links = hide_links_under(&dir, FolderIds::Kept);
        let out = TestDir::new("deep-twins-and-a-loop-out");
        let engine = TestOperations::new();
        let picked = [dir.join("album")];
        let events = if copies {
            let events = Arc::new(CollectorEventSink::new());
            let (state, config) = (engine.new_state(), WriteOperationConfig::default());
            crate::transfer::copy::copy_files_with_progress_inner(&*events, "both", &state, &picked, &out, &config)
                .expect("the copy completes");
            events
        } else {
            run_cross_fs_move(&engine, &picked, &out, ConflictResolution::Stop, "both").expect("the move completes")
        };
        let complete = completed(&events);
        // `a.txt`, `b.txt`, the linked folder's file, and the reachable twin; then the two skips.
        assert_eq!((complete.files_processed, complete.files_skipped), (6, 2), "{copies}");
        let said = complete.out_of_reach.expect("it says what stayed");
        assert_eq!((said.skipped_files, said.folders_kept), (1, u32::from(!copies)));
        assert_eq!(really_in(&out.join("album/sub")), ["b.txt", ROW]);
        assert_eq!(std::fs::read(sub.join(HIDDEN)).expect("it stayed"), b"decomposed");
    }
}

// Copy and merge.

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_copy_takes_the_reachable_twin_once_and_says_what_it_left_out() {
    for preview in [false, true] {
        let share = Share::twins("deep-twins-copy");
        let preview = match preview {
            true => Some(share.previewed("root", ScanPreviewPurpose::Transfer).await),
            false => None,
        };
        let events = share
            .copy_picked("root", &share.out(), ConflictResolution::Rename, preview)
            .await;
        share.assert_the_other_one_stayed();
        assert_eq!(really_in(&share.out().join("letters/old")), [ROW, "plain.txt"]);
        assert_says(&events, ROW, 1, 0, 0);
        let complete = completed(&events);
        assert_eq!((complete.files_processed, complete.files_skipped), (3, 1));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_copy_goes_on_past_folders_and_files_it_cannot_reach() {
    let folders = Share::twin_folders("deep-twins-copy-folders");
    let events = folders
        .copy_picked("root", &folders.out(), ConflictResolution::Stop, None)
        .await;
    let into = folders.out().join("letters/old");
    assert_eq!(really_in(&into), [FOLDER_ROW, "plain.txt"]);
    let inside = std::fs::read_to_string(into.join(FOLDER_ROW).join("inside.txt"));
    assert_eq!(inside.expect("it's there"), FOLDER_ROW, "the one that opens");
    assert_says(&events, FOLDER_ROW, 1, 0, 0);

    let alone = Share::unreachable("deep-twins-copy-alone");
    let events = alone
        .copy_picked("root", &alone.out(), ConflictResolution::Stop, None)
        .await;
    assert_eq!(really_in(&alone.out().join("letters/old")), ["plain.txt"]);
    assert_says(&events, ROW, 1, 0, 0);
}

/// A folder that's there already lists a look-alike no lookup finds, of a file and of a folder.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_merging_copy_adds_no_look_alike() {
    for row in [ROW, FOLDER_ROW] {
        let (share, into) = Share::merging_onto_unreachable("deep-twins-copy-into", row);
        let events = share
            .copy_picked("root", &share.out(), ConflictResolution::Overwrite, None)
            .await;
        assert_eq!(
            really_in(&into),
            ["plain.txt", HIDDEN],
            "{row}: no second one beside it"
        );
        assert_says(&events, row, 0, 1, 0);
        assert_eq!(completed(&events).files_skipped, 1, "{row}");
    }
}

/// Every file of a folder the destination can't take stays out, and it's said once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_merging_copy_leaves_a_whole_folder_out_and_says_it_once() {
    let (share, into) = Share::merging_onto_unreachable("deep-twins-copy-into-many", FOLDER_ROW);
    std::fs::write(share.old().join(FOLDER_ROW).join("second.txt"), b"two").expect("a file");
    std::fs::create_dir(share.old().join(FOLDER_ROW).join("empty")).expect("a folder");
    let events = share
        .copy_picked("root", &share.out(), ConflictResolution::Overwrite, None)
        .await;
    assert_eq!(really_in(&into), ["plain.txt", HIDDEN]);
    assert_says(&events, FOLDER_ROW, 0, 1, 0);
    assert_eq!(completed(&events).files_skipped, 2);
}

/// The clash with an item a lookup does find is still an ordinary one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_merging_copy_still_replaces_the_twin_that_opens() {
    let mut share = Share::new("deep-twins-copy-over");
    std::fs::write(share.old().join(ROW), b"incoming").expect("a file to bring");
    let into = share.out().join("letters/old");
    std::fs::create_dir_all(&into).expect("a folder to merge into");
    std::fs::write(into.join(ROW), b"composed").expect("the reachable one");
    share.hide(&into, ROW);
    let events = share
        .copy_picked("root", &share.out(), ConflictResolution::Overwrite, None)
        .await;
    assert_eq!(std::fs::read(into.join(ROW)).expect("it's there"), b"incoming");
    assert_eq!(std::fs::read(into.join(HIDDEN)).expect("it's there"), b"decomposed");
    assert_eq!(completed(&events).out_of_reach, None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_copy_to_a_server_takes_the_reachable_twin_once() {
    let share = Share::twins("deep-twins-copy-server");
    let server = share.server();
    let events = share
        .copy_picked("server", Path::new("/"), ConflictResolution::Rename, None)
        .await;
    assert_eq!(on_server(&server, "/letters/old").await, [ROW, "plain.txt"]);
    assert_says(&events, ROW, 1, 0, 0);
    let complete = completed(&events);
    assert_eq!((complete.files_processed, complete.files_skipped), (3, 1));
}

/// From a server onto the mount, through the volume engine's own landing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn nothing_off_a_server_lands_beside_a_file_no_lookup_finds() {
    for copies in [true, false] {
        for row in [ROW, FOLDER_ROW] {
            let mut share = Share::new("deep-twins-from-server");
            let into = share.out().join("letters/old");
            std::fs::create_dir_all(&into).expect("a folder to merge into");
            share.hide(&into, row);
            let server = share.server();
            server
                .create_directory_all(&app_path_buf("/letters/old"))
                .await
                .expect("a folder");
            let incoming = if row == ROW {
                format!("/letters/old/{ROW}")
            } else {
                let folder = app_path_buf(&format!("/letters/old/{FOLDER_ROW}"));
                server.create_directory(&folder).await.expect("a folder");
                format!("/letters/old/{FOLDER_ROW}/inside.txt")
            };
            server
                .create_file(&app_path_buf(&incoming), b"incoming")
                .await
                .expect("a file to bring");
            let events = share.transfer_from_server(copies).await;
            assert_eq!(really_in(&into), [HIDDEN], "{row}: no second one beside it");
            assert!(server.exists(&app_path_buf(&incoming)).await, "{row}: the source stays");
            assert_says(&events, row, 0, 1, u32::from(!copies));
        }
    }
}

async fn on_server(server: &InMemoryVolume, dir: &str) -> Vec<String> {
    let rows = server.list_directory(&app_path_buf(dir), None).await.expect("it lists");
    let mut names: Vec<String> = rows.iter().map(|entry| entry.name.wire().into_owned()).collect();
    names.sort();
    names
}

impl Share {
    /// `letters/old` holding `row`, beside an `out/letters/old` that lists `row` for an item no
    /// lookup finds.
    fn merging_onto_unreachable(label: &str, row: &str) -> (Self, PathBuf) {
        let mut share = Self::new(label);
        if row == ROW {
            std::fs::write(share.old().join(row), b"incoming").expect("a file to bring");
        } else {
            std::fs::create_dir(share.old().join(row)).expect("a folder to bring");
            std::fs::write(share.old().join(row).join("inside.txt"), b"incoming").expect("a file");
        }
        let into = share.out().join("letters/old");
        std::fs::create_dir_all(&into).expect("a folder to merge into");
        share.hide(&into, row);
        (share, into)
    }

    async fn copy_picked(
        &self,
        to: &str,
        into: &Path,
        resolution: ConflictResolution,
        preview_id: Option<String>,
    ) -> Arc<CollectorEventSink> {
        let into = if to == "root" {
            app_path_of(into).wire().into_owned()
        } else {
            into.to_string_lossy().into_owned()
        };
        let config = VolumeCopyConfig {
            conflict_resolution: resolution,
            preview_id,
            ..VolumeCopyConfig::default()
        };
        self.copy(("root", app_path_of(&self.picked())), (to, into), config)
            .await
    }

    async fn copy(
        &self,
        (from, picked): (&str, AppPathBuf),
        (to, into): (&str, String),
        config: VolumeCopyConfig,
    ) -> Arc<CollectorEventSink> {
        let events = Arc::new(CollectorEventSink::new());
        let sink = Arc::clone(&events) as _;
        let start = (self.engine).start_volume_copy(
            sink,
            from.into(),
            vec![picked],
            to.into(),
            into,
            config,
            Initiator::User,
            None,
        );
        start.await.expect("it starts");
        settled(&events).await;
        events
    }

    /// The server's `/letters`, into `out/`.
    async fn transfer_from_server(&self, copies: bool) -> Arc<CollectorEventSink> {
        let picked = app_path_buf("/letters");
        let into = app_path_of(&self.out()).wire().into_owned();
        let config = VolumeCopyConfig {
            conflict_resolution: ConflictResolution::Overwrite,
            ..VolumeCopyConfig::default()
        };
        if copies {
            return self.copy(("server", picked), ("root", into), config).await;
        }
        self.move_to(("server", picked), ("root", into), config).await
    }
}

// Compress. Into a zip that's there already: `archive_edit/copy_into_tests.rs`.

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_compress_packs_the_reachable_twin_once_and_says_what_it_left_out() {
    for (share, row, packed) in [
        (Share::twins("deep-twins-zip"), ROW, Some(ROW.to_string())),
        (Share::unreachable("deep-twins-zip-alone"), ROW, None),
        (
            Share::twin_folders("deep-twins-zip-folders"),
            FOLDER_ROW,
            Some(format!("{FOLDER_ROW}/inside.txt")),
        ),
    ] {
        let zip = share.out().join("new.zip");
        let events = share.compress_picked(&zip).await;
        assert_says(&events, row, 1, 0, 0);
        assert_eq!(completed(&events).files_skipped, 1);
        let mut expected: Vec<String> = ["plain.txt".to_string()].into_iter().chain(packed).collect();
        expected.sort();
        assert_eq!(files_in_zip(&zip), expected);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_compress_adds_a_second_archive_that_looks_the_same() {
    let mut share = Share::new("deep-twins-zip-name");
    share.hide(&share.out(), "cafe\u{301}.zip");
    for asked in ["caf\u{e9}.zip", "cafe\u{301}.zip"] {
        let started = share
            .start_compress(&share.out().join(asked), Arc::new(CollectorEventSink::new()))
            .await;
        assert!(
            matches!(&started, Err(WriteOperationError::NameOutOfReach { path }) if path.ends_with(asked)),
            "{started:?}"
        );
    }
    assert_eq!(really_in(&share.out()), [HIDDEN]);
}

/// "Move into the archive" then removes only what the archive holds, ❌ never the file it lacks.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_into_a_new_archive_leaves_the_other_twin_in_its_folder() {
    let share = Share::twins("deep-twins-zip-move");
    // Long settled, so each file's date vouches for it.
    let settled = std::time::SystemTime::now() - Duration::from_secs(3600);
    for name in ["plain.txt", ROW, HIDDEN] {
        let file = std::fs::File::options().write(true).open(share.old().join(name));
        (file.expect("a file").set_modified(settled)).expect("an older date");
    }
    let events = Arc::new(CollectorEventSink::new());
    let config = VolumeCopyConfig {
        remember_originals: true,
        ..VolumeCopyConfig::default()
    };
    let zip = app_path_of(&share.out().join("new.zip")).wire().into_owned();
    let (sink, picked) = (Arc::clone(&events) as _, vec![app_path_of(&share.picked())]);
    let start = (share.engine).start_volume_compress(
        sink,
        "root".into(),
        picked.clone(),
        "root".into(),
        zip,
        config,
        None,
        Initiator::User,
    );
    let packed_by = start.await.expect("it starts").operation_id;
    self::settled(&events).await;
    assert_says(&events, ROW, 1, 0, 0);

    let events = Arc::new(CollectorEventSink::new());
    let config = WriteOperationConfig {
        packed_by: Some(packed_by),
        ..WriteOperationConfig::default()
    };
    let sink = Arc::clone(&events) as _;
    (share.engine)
        .delete_files_start(sink, picked, config, Some("root".into()), Initiator::User, None)
        .await
        .expect("it starts");
    self::settled(&events).await;
    share.assert_the_other_one_stayed();
    assert_eq!(really_in(&share.old()), [HIDDEN], "what the archive holds went");
    let zipped = files_in_zip(&share.out().join("new.zip"));
    assert_eq!(zipped, [ROW, "plain.txt"], "and it's all there");
}

/// The files `zip` holds under `letters/old/`, sorted, an entry packed twice listed twice.
fn files_in_zip(zip: &Path) -> Vec<String> {
    let bytes = std::fs::read(zip).expect("the zip");
    let mut names = Vec::new();
    // Off the central directory's own records, since a reader folds two entries of one name.
    let mut at = 0;
    while let Some(found) = bytes[at..].windows(4).position(|window| window == b"PK\x01\x02") {
        let record = &bytes[at + found..];
        let length = usize::from(u16::from_le_bytes([record[28], record[29]]));
        let name = String::from_utf8_lossy(&record[46..46 + length]).into_owned();
        if let Some(file) = name
            .strip_prefix("letters/old/")
            .filter(|file| !file.is_empty() && !file.ends_with('/'))
        {
            names.push(file.to_string());
        }
        at += found + 46 + length;
    }
    names.sort();
    names
}

impl Share {
    async fn start_compress(
        &self,
        zip: &Path,
        events: Arc<CollectorEventSink>,
    ) -> Result<crate::types::WriteOperationStartResult, WriteOperationError> {
        (self.engine)
            .start_volume_compress(
                events,
                "root".into(),
                vec![app_path_of(&self.picked())],
                "root".into(),
                app_path_of(zip).wire().into_owned(),
                VolumeCopyConfig::default(),
                None,
                Initiator::User,
            )
            .await
    }

    async fn compress_picked(&self, zip: &Path) -> Arc<CollectorEventSink> {
        let events = Arc::new(CollectorEventSink::new());
        (self.start_compress(zip, Arc::clone(&events)).await).expect("it starts");
        settled(&events).await;
        events
    }

    async fn move_to(
        &self,
        (from, picked): (&str, AppPathBuf),
        (to, into): (&str, String),
        config: VolumeCopyConfig,
    ) -> Arc<CollectorEventSink> {
        let events = Arc::new(CollectorEventSink::new());
        let sink = Arc::clone(&events) as _;
        let start = (self.engine).start_volume_move(
            sink,
            from.into(),
            vec![picked],
            to.into(),
            into,
            config,
            Initiator::User,
            None,
        );
        start.await.expect("it starts");
        settled(&events).await;
        events
    }
}

// Delete.

/// Both walkers: the local disk's, and the volume one a share registered on its own takes.
const DELETES: [&str; 2] = ["root", "smb-1"];

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_delete_leaves_the_other_twin_and_says_so() {
    for volume in DELETES {
        let share = Share::twins("deep-twins-delete");
        let events = share.delete_picked(volume, None).await;
        share.assert_the_other_one_stayed();
        assert_eq!(really_in(&share.old()), [HIDDEN], "{volume}: the rest went");
        assert_says(&events, ROW, 1, 0, 0);
        share.assert_not_reported_gone(&events);
        let done = completed(&events);
        assert_eq!(
            (done.files_processed, done.files_skipped),
            (3, 1),
            "{volume}: plain.txt and the reachable one went"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_delete_goes_on_past_two_folders_under_one_name() {
    for volume in DELETES {
        let share = Share::twin_folders("deep-twins-delete-folders");
        let events = share.delete_picked(volume, None).await;
        assert_eq!(really_in(&share.old()), [HIDDEN], "{volume}");
        assert_eq!(really_in(&share.old().join(HIDDEN)), ["inside.txt"], "{volume}: whole");
        assert_says(&events, FOLDER_ROW, 1, 0, 0);
        share.assert_not_reported_gone(&events);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_delete_goes_on_past_a_file_no_lookup_finds() {
    for volume in DELETES {
        let share = Share::unreachable("deep-twins-delete-alone");
        let events = share.delete_picked(volume, None).await;
        share.assert_the_other_one_stayed();
        assert_eq!(really_in(&share.old()), [HIDDEN], "{volume}: the rest went");
        assert_says(&events, ROW, 1, 0, 0);
        share.assert_not_reported_gone(&events);
    }
}

/// The dialog's scan ran first and the delete works off its list.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_delete_off_its_dialogs_scan_says_so_too() {
    for volume in DELETES {
        let share = Share::twins("deep-twins-delete-preview");
        let preview = share.previewed(volume, ScanPreviewPurpose::Delete).await;
        let events = share.delete_picked(volume, Some(preview)).await;
        share.assert_the_other_one_stayed();
        assert_eq!(really_in(&share.old()), [HIDDEN], "{volume}: the rest went");
        assert_says(&events, ROW, 1, 0, 0);
    }
}

/// Any folder that stays is said, whatever keeps it: here a file that arrived after the scan. The
/// refusal names the folder and why, and by then everything else is gone. The volume walker's own:
/// `delete/folder_stayed.rs`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_delete_never_says_done_over_a_folder_that_stayed() {
    let share = Share::new("deep-twins-delete-newcomer");
    let sibling = share.picked().join("new");
    std::fs::create_dir(&sibling).expect("a folder beside it");
    std::fs::write(sibling.join("gone.txt"), b"x").expect("a file in it");
    let preview = share.previewed("root", ScanPreviewPurpose::Delete).await;
    std::fs::write(share.old().join("arrived.txt"), b"new").expect("a newcomer");
    let events = share.delete_picked("root", Some(preview)).await;
    assert!(events.complete.lock_ignore_poison().is_empty(), "not done");
    let errors = events.errors.lock_ignore_poison();
    let error = &errors.first().expect("it says which folder").error;
    assert!(
        matches!(
            error,
            WriteOperationError::FolderStayed { path, holds_items: true, .. } if path.ends_with("letters/old")
        ),
        "{error:?}"
    );
    assert_eq!(really_in(&share.old()), ["arrived.txt"]);
    assert!(!sibling.exists(), "the rest went");
}

/// Picked itself, a file no lookup finds is there all the same, ❌ never "already gone".
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_delete_or_trash_calls_a_file_no_lookup_finds_already_gone() {
    for volume in ["root", "smb-1", "trash"] {
        let share = Share::unreachable("deep-twins-picked-alone");
        share.register_own_volume();
        let events = Arc::new(CollectorEventSink::new());
        let (picked, config) = (
            vec![app_path_of(&share.old().join(ROW))],
            WriteOperationConfig::default(),
        );
        let sink = Arc::clone(&events) as _;
        if volume == "trash" {
            let start = (share.engine).trash_files_start(sink, picked, None, config, Initiator::User, None);
            start.await.expect("it starts");
        } else {
            let start =
                (share.engine).delete_files_start(sink, picked, config, Some(volume.into()), Initiator::User, None);
            start.await.expect("it starts");
        }
        settled(&events).await;
        share.assert_the_other_one_stayed();
        assert_eq!(completed(&events).already_gone, None, "{volume}");
        assert_says(&events, ROW, 1, 0, 0);
        assert!(
            !events.source_items_done.lock_ignore_poison()[0].source_removed,
            "{volume}"
        );
    }
}

/// Picked itself for a copy, a move, or a compress, it's there all the same, so the refusal says why
/// it can't be taken, ❌ never that it isn't there.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_transfer_says_a_picked_file_no_lookup_finds_is_missing() {
    let ways = ["copy", "move", "copy to a server", "move to a server", "compress"];
    for (way, previews) in ways.into_iter().flat_map(|way| [(way, false), (way, true)]) {
        let share = Share::unreachable("deep-twins-picked-transfer");
        let server = share.server();
        let picked = app_path_of(&share.old().join(ROW));
        let events = Arc::new(CollectorEventSink::new());
        let sink = Arc::clone(&events) as _;
        let out = app_path_of(&share.out()).wire().into_owned();
        let (to, into) = if way.ends_with("server") {
            ("server", "/".to_string())
        } else {
            ("root", out)
        };
        let config = VolumeCopyConfig {
            preview_id: if previews {
                Some(share.previewing(vec![picked.clone()]).await)
            } else {
                None
            },
            ..VolumeCopyConfig::default()
        };
        let (from, to, sources) = ("root".into(), to.into(), vec![picked]);
        let engine = &share.engine;
        let started = if way.starts_with("copy") {
            engine
                .start_volume_copy(sink, from, sources, to, into, config, Initiator::User, None)
                .await
        } else if way.starts_with("move") {
            engine
                .start_volume_move(sink, from, sources, to, into, config, Initiator::User, None)
                .await
        } else {
            let zip = app_path_of(&share.out().join("new.zip")).wire().into_owned();
            (engine.start_volume_compress(sink, from, sources, to, zip, config, None, Initiator::User)).await
        };
        let error = match started {
            Err(error) => error,
            Ok(_) => {
                settled(&events).await;
                let errors = events.errors.lock_ignore_poison();
                errors
                    .first()
                    .unwrap_or_else(|| panic!("{way}: it stops"))
                    .error
                    .clone()
            }
        };
        assert!(
            matches!(&error, WriteOperationError::ItemOutOfReach { path } if path.ends_with(ROW)),
            "{way}, previewed {previews}: {error:?}"
        );
        share.assert_the_other_one_stayed();
        assert!(really_in(&share.out()).is_empty(), "{way}");
        assert!(on_server(&server, "/").await.is_empty(), "{way}");
    }
}

impl Share {
    fn assert_not_reported_gone(&self, events: &CollectorEventSink) {
        let picked = app_path_of(&self.picked()).wire().into_owned();
        let reported = events.source_items_done.lock_ignore_poison();
        let last = reported.iter().rfind(|item| item.source_path == picked);
        assert!(last.is_some_and(|item| !item.source_removed), "{last:?}");
    }

    /// A transfer dialog's scan of `sources`, which finds one missing.
    async fn previewing(&self, sources: Vec<AppPathBuf>) -> String {
        let events = Arc::new(CollectorScanPreviewSink::new());
        let (sink, preview) = (Arc::clone(&events) as _, "preview-missing".to_string());
        let purpose = ScanPreviewPurpose::Transfer;
        (self.engine)
            .start_scan_preview(
                sink,
                preview.clone(),
                sources,
                "root".into(),
                50,
                purpose,
                OsJunkFiles::Include,
            )
            .await
            .expect("it starts");
        wait_until_async(PATIENCE, "the preview's scan", move || {
            !events.errors.lock_ignore_poison().is_empty()
        })
        .await;
        preview
    }

    async fn previewed(&self, volume: &str, purpose: ScanPreviewPurpose) -> String {
        self.register_own_volume();
        let preview = format!("preview-{volume}");
        let events = Arc::new(CollectorScanPreviewSink::new());
        (self.engine)
            .start_scan_preview(
                Arc::clone(&events) as _,
                preview.clone(),
                vec![app_path_of(&self.picked())],
                volume.into(),
                50,
                purpose,
                OsJunkFiles::Include,
            )
            .await
            .expect("it starts");
        wait_until_async(PATIENCE, "the preview's scan", move || {
            !events.complete.lock_ignore_poison().is_empty()
        })
        .await;
        preview
    }

    /// The share as a volume of its own, `smb-1`.
    fn register_own_volume(&self) {
        let host = cmdr_fs::volume::host::VolumeHost::detached();
        let volume = crate::local_disk::folder_volume("Share", self.root.join("share"), host);
        self.engine.volumes().register("smb-1", volume);
    }

    async fn delete_picked(&self, volume: &str, preview_id: Option<String>) -> Arc<CollectorEventSink> {
        self.register_own_volume();
        let events = Arc::new(CollectorEventSink::new());
        let config = WriteOperationConfig {
            preview_id,
            ..WriteOperationConfig::default()
        };
        (self.engine)
            .delete_files_start(
                Arc::clone(&events) as _,
                vec![app_path_of(&self.picked())],
                config,
                Some(volume.into()),
                Initiator::User,
                None,
            )
            .await
            .expect("it starts");
        settled(&events).await;
        events
    }

    /// Another server, which keeps names byte for byte.
    fn server(&self) -> Arc<InMemoryVolume> {
        let server = Arc::new(InMemoryVolume::new("server").with_space_info(10_000_000, 10_000_000));
        self.engine.volumes().register("server", Arc::clone(&server) as _);
        server
    }

    async fn move_picked(
        &self,
        from: &str,
        to: &str,
        into: &Path,
        resolution: ConflictResolution,
    ) -> Arc<CollectorEventSink> {
        let into = if to == "root" {
            app_path_of(into).wire().into_owned()
        } else {
            into.to_string_lossy().into_owned()
        };
        let config = VolumeCopyConfig {
            conflict_resolution: resolution,
            ..VolumeCopyConfig::default()
        };
        self.move_to((from, app_path_of(&self.picked())), (to, into), config)
            .await
    }
}
