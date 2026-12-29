//! The shared walk, against a tree held in a map.
//!
//! ❗ These are the cells that used to live once per backend. The walk is the
//! arithmetic behind a transfer estimate, so a wrong total here is a wrong
//! number under the user's decision to proceed.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use super::*;
use crate::app_name;
use crate::app_path::PathArithmetic;
use crate::ignore_poison::IgnorePoison;
use crate::volume::{ListingProgress, ScanOutages, ScanReadJudge, ScanReadNext, ScanStop, ScanStopSignal};

/// A tree with no server under it: a map of directory path to its children.
struct FakeTree {
    dirs: HashMap<String, Vec<FileEntry>>,
    files: HashMap<String, u64>,
    /// Every path the walk asked about, so a cell can hold it to one listing
    /// per directory and no stat per child.
    asked: Mutex<Vec<String>>,
    /// What `ScanSource::keeps_files` answers.
    keeps_files: bool,
    /// Paths whose next read (a listing or a stat) fails as a dropped session
    /// would, once each.
    drops_at: Mutex<Vec<String>>,
}

impl FakeTree {
    fn new() -> Self {
        Self {
            dirs: HashMap::new(),
            files: HashMap::new(),
            asked: Mutex::new(Vec::new()),
            keeps_files: false,
            drops_at: Mutex::new(Vec::new()),
        }
    }

    /// The next read of `path` fails as a dropped session would, once.
    fn dropping_at(self, path: &str) -> Self {
        self.drops_at.lock_ignore_poison().push(path.to_string());
        self
    }

    fn drop_if_armed(&self, key: &str) -> Result<(), VolumeError> {
        let mut armed = self.drops_at.lock_ignore_poison();
        match armed.iter().position(|p| p == key) {
            Some(at) => {
                armed.remove(at);
                Err(VolumeError::DeviceDisconnected("the session is down".into()))
            }
            None => Ok(()),
        }
    }

    fn with_dir(mut self, path: &str, children: &[(&str, bool, u64)]) -> Self {
        let entries = children
            .iter()
            .map(|(name, is_dir, size)| {
                let child = format!("{}/{name}", path.trim_end_matches('/'));
                let mut entry = FileEntry::test_row(name, child, *is_dir, false);
                entry.size = (!*is_dir).then_some(*size);
                entry.modified_at = (!*is_dir).then_some(DATED_FROM + *size);
                entry
            })
            .collect();
        self.dirs.insert(path.to_string(), entries);
        for (name, is_dir, size) in children {
            if !is_dir {
                self.files
                    .insert(format!("{}/{name}", path.trim_end_matches('/')), *size);
            }
        }
        self
    }

    /// Adds one SYMLINKED directory child to an existing directory. The target
    /// is a real directory in the map, so a walk that follows the link would
    /// find something to count.
    fn with_symlinked_dir(mut self, parent: &str, name: &str) -> Self {
        let child = format!("{}/{name}", parent.trim_end_matches('/'));
        let entry = FileEntry::test_row(name, child, true, true);
        self.dirs.entry(parent.to_string()).or_default().push(entry);
        self
    }

    fn listings_of(&self, path: &str) -> usize {
        self.asked.lock_ignore_poison().iter().filter(|p| *p == path).count()
    }
}

impl ScanSource for FakeTree {
    fn scan_stat<'a>(&'a self, path: &'a AppPath) -> Walking<'a, FileEntry> {
        Box::pin(async move {
            let key = path.as_str().to_string();
            self.drop_if_armed(&key)?;
            let name = path
                .file_name()
                .map(|name| name.as_str().to_owned())
                .unwrap_or_default();
            if self.dirs.contains_key(&key) {
                return Ok(FileEntry::test_row(name, key, true, false));
            }
            match self.files.get(&key) {
                Some(size) => {
                    let mut entry = FileEntry::test_row(name, key, false, false);
                    entry.size = Some(*size);
                    entry.modified_at = Some(DATED_FROM + *size);
                    Ok(entry)
                }
                None => Err(VolumeError::NotFound(key)),
            }
        })
    }

    fn scan_list<'a>(&'a self, path: &'a AppPath) -> Walking<'a, Vec<FileEntry>> {
        Box::pin(async move {
            let key = path.as_str().to_string();
            self.asked.lock_ignore_poison().push(key.clone());
            self.drop_if_armed(&key)?;
            self.dirs.get(&key).cloned().ok_or(VolumeError::NotFound(key))
        })
    }

    fn keeps_files(&self) -> bool {
        self.keeps_files
    }
}

/// Every fake file's date is this plus its size, so a cell can tell them apart.
const DATED_FROM: u64 = 1_700_000_000;

/// A tree thousands of levels deep scans on a small stack: the walk keeps the
/// folders it's inside on the heap, so depth costs it no stack (#1541). A walk
/// that nests a future per level aborts this test binary instead.
#[test]
fn a_tree_thousands_of_levels_deep_scans_on_a_small_stack() {
    const DEPTH: usize = 2_000;
    let mut tree = FakeTree::new();
    let mut level = String::from("/top");
    for _ in 0..DEPTH {
        tree = tree.with_dir(&level, &[("d", true, 0)]);
        level.push_str("/d");
    }
    tree = tree.with_dir(&level, &[("bottom.txt", false, 7)]);

    let scanned = std::thread::Builder::new()
        .stack_size(256 * 1024)
        .spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
            runtime.block_on(async { scan_tree(&tree, crate::app_path!("/top"), &ScanBoundary::silent()).await })
        })
        .unwrap()
        .join()
        .expect("the scan ends without overflowing its stack")
        .expect("the scan");

    assert_eq!(
        (scanned.file_count, scanned.dir_count, scanned.total_bytes),
        (1, DEPTH + 1, 7)
    );
}

#[tokio::test]
async fn a_backend_that_keeps_files_gets_every_files_size_and_date() {
    let mut tree = FakeTree::new()
        .with_dir("/top", &[("a.txt", false, 10), ("sub", true, 0)])
        .with_dir("/top/sub", &[("b.txt", false, 5)])
        .with_dir("/other", &[("c.txt", false, 7)]);
    tree.keeps_files = true;

    let boundary = ScanBoundary::silent();
    let batch = scan_trees(
        &tree,
        &[
            crate::app_path!("/top").to_owned(),
            crate::app_path!("/other/c.txt").to_owned(),
        ],
        &boundary,
    )
    .await
    .expect("the batch");

    let mut files = batch.files.expect("kept");
    files.sort_by_key(|file| file.size);
    let dated = |size: u64| ScannedFile {
        size,
        modified_at: Some(DATED_FROM + size),
    };
    assert_eq!(files, vec![dated(5), dated(7), dated(10)]);
}

/// The walk hands its recorder every entry in the caller's path form: the
/// selected paths as given, each child joined below its parent. A symlinked
/// directory is one entry, never a subtree, exactly as the counts treat it.
#[tokio::test]
async fn the_walk_records_every_entry_under_the_callers_paths() {
    use crate::testing::scan_recording::{Recorded, ScanRecording};

    let tree = FakeTree::new()
        .with_dir("/top", &[("a.txt", false, 10), ("sub", true, 0)])
        .with_dir("/top/sub", &[("b.txt", false, 5)])
        .with_symlinked_dir("/top", "link")
        .with_dir("/other", &[("c.txt", false, 7)]);
    let recording = Arc::new(ScanRecording::default());
    let boundary = ScanBoundary::silent().recording_to(Arc::clone(&recording) as Arc<dyn crate::volume::ScanRecorder>);

    scan_trees(
        &tree,
        &[
            crate::app_path!("/top").to_owned(),
            crate::app_path!("/other/c.txt").to_owned(),
        ],
        &boundary,
    )
    .await
    .expect("the batch");

    assert_eq!(
        recording.sorted(),
        vec![
            Recorded::dir("/top"),
            Recorded::dir("/top/sub"),
            Recorded::file("/other/c.txt", 7),
            Recorded::file("/top/a.txt", 10),
            Recorded::file("/top/link", 0),
            Recorded::file("/top/sub/b.txt", 5),
        ]
    );
}

/// A transfer that skips OS junk files counts and records none of
/// them, at any depth, while a FOLDER of such a name and a selected one still
/// count (#314, #1305).
#[tokio::test]
async fn a_walk_leaving_out_os_junk_files_neither_counts_nor_records_them() {
    use crate::os_junk_files::{OsJunkFiles, SAMPLE_JUNK_NAMES};
    use crate::testing::scan_recording::{Recorded, ScanRecording};

    let [junk, other_junk, ..] = SAMPLE_JUNK_NAMES;
    let junk_folder = format!("/top/{other_junk}");
    let picked = format!("/picked/{junk}");
    let tree = FakeTree::new()
        .with_dir(
            "/top",
            &[(junk, false, 6_148), ("a.txt", false, 10), (other_junk, true, 0)],
        )
        .with_dir(&junk_folder, &[(junk, false, 4_096), ("b.txt", false, 5)])
        .with_dir("/picked", &[(junk, false, 3)]);
    let recording = Arc::new(ScanRecording::default());
    let boundary = ScanBoundary::silent()
        .recording_to(Arc::clone(&recording) as Arc<dyn crate::volume::ScanRecorder>)
        .leaving_out(OsJunkFiles::Skip);

    let batch = scan_trees(
        &tree,
        &[
            crate::app_path!("/top").to_owned(),
            crate::testing::app_path_of_wire(&picked),
        ],
        &boundary,
    )
    .await
    .expect("the batch");

    assert_eq!(
        batch.aggregate.file_count, 3,
        "a.txt, b.txt, and the selected junk file"
    );
    assert_eq!(batch.aggregate.total_bytes, 18);
    let mut want = vec![
        Recorded::dir("/top"),
        Recorded::dir(&junk_folder),
        Recorded::file(&picked, 3),
        Recorded::file(&format!("{junk_folder}/b.txt"), 5),
        Recorded::file("/top/a.txt", 10),
    ];
    want.sort();
    assert_eq!(recording.sorted(), want);
}

#[tokio::test]
async fn a_backend_that_does_not_keep_files_gets_none() {
    let tree = FakeTree::new().with_dir("/top", &[("a.txt", false, 10)]);
    let boundary = ScanBoundary::silent();
    let batch = scan_trees(&tree, &[crate::app_path!("/top").to_owned()], &boundary)
        .await
        .expect("the batch");
    assert_eq!(batch.files, None);
}

fn item(name: &str, size: u64, is_directory: bool) -> SourceItemInfo {
    SourceItemInfo {
        name: name.to_string(),
        size,
        modified: None,
        is_directory,
    }
}

#[tokio::test]
async fn a_subtree_counts_every_level_and_keeps_dedup_in_lockstep() {
    let tree = FakeTree::new()
        .with_dir("/top", &[("a.txt", false, 10), ("deep", true, 0)])
        .with_dir("/top/deep", &[("b.txt", false, 32), ("c.txt", false, 8)]);
    let boundary = ScanBoundary::silent();

    let scan = scan_tree(&tree, crate::app_path!("/top"), &boundary)
        .await
        .expect("the walk");

    assert_eq!(scan.file_count, 3);
    assert_eq!(scan.dir_count, 2, "the top and the nested directory both count");
    assert_eq!(scan.total_bytes, 50);
    assert_eq!(
        scan.dedup_bytes, scan.total_bytes,
        "a backend reaching this walk has no link count, so the two move together"
    );
    assert!(scan.top_level_is_directory);
}

#[tokio::test]
async fn a_single_file_is_one_file_and_no_directory() {
    let tree = FakeTree::new().with_dir("/top", &[("a.txt", false, 10)]);
    let boundary = ScanBoundary::silent();

    let scan = scan_tree(&tree, crate::app_path!("/top/a.txt"), &boundary)
        .await
        .expect("the walk");

    assert_eq!((scan.file_count, scan.dir_count, scan.total_bytes), (1, 0, 10));
    assert!(!scan.top_level_is_directory);
}

#[tokio::test]
async fn the_walk_lists_each_directory_once_and_stats_no_child() {
    // ❗ The cell behind the module's cost claim: a stat per child turns a
    // 1,000-file folder from one round trip into a thousand.
    let tree = FakeTree::new()
        .with_dir("/top", &[("a.txt", false, 1), ("b.txt", false, 2), ("deep", true, 0)])
        .with_dir("/top/deep", &[("c.txt", false, 4)]);
    let boundary = ScanBoundary::silent();

    scan_tree(&tree, crate::app_path!("/top"), &boundary)
        .await
        .expect("the walk");

    assert_eq!(tree.listings_of("/top"), 1);
    assert_eq!(tree.listings_of("/top/deep"), 1);
    assert_eq!(tree.listings_of("/top/a.txt"), 0, "a file is never listed or stat'd");
}

#[tokio::test]
async fn a_batch_keeps_climbing_across_paths_rather_than_restarting() {
    let tree = FakeTree::new().with_dir("/top", &[("a.txt", false, 10), ("b.txt", false, 5)]);
    let seen: Mutex<Vec<ListingProgress>> = Mutex::new(Vec::new());
    let on_progress = |progress: ListingProgress| seen.lock_ignore_poison().push(progress);

    let boundary = ScanBoundary::new(Some(&on_progress));
    let batch = scan_trees(
        &tree,
        &[
            crate::app_path!("/top/a.txt").to_owned(),
            crate::app_path!("/top/b.txt").to_owned(),
        ],
        &boundary,
    )
    .await
    .expect("the batch");

    assert_eq!(batch.aggregate.file_count, 2);
    assert_eq!(batch.aggregate.total_bytes, 15);
    assert_eq!(batch.per_path.len(), 2);
    let counts: Vec<usize> = seen.lock_ignore_poison().iter().map(|p| p.files).collect();
    assert_eq!(counts, vec![1, 2], "the second path continues the first's count");
}

#[tokio::test]
async fn a_batch_of_one_carries_the_top_level_type_and_a_batch_of_two_does_not() {
    // ❗ The transfer driver reads `top_level_is_directory` to decide whether a
    // paste lands INTO a folder or beside it, and an aggregate over several
    // paths has no one answer.
    let tree = FakeTree::new()
        .with_dir("/top", &[("only", true, 0), ("a.txt", false, 3)])
        .with_dir("/top/only", &[]);

    let one = scan_trees(
        &tree,
        &[crate::app_path!("/top/only").to_owned()],
        &ScanBoundary::silent(),
    )
    .await
    .expect("the batch");
    assert!(one.aggregate.top_level_is_directory);

    let two = scan_trees(
        &tree,
        &[
            crate::app_path!("/top/only").to_owned(),
            crate::app_path!("/top/a.txt").to_owned(),
        ],
        &ScanBoundary::silent(),
    )
    .await
    .expect("the batch");
    assert!(!two.aggregate.top_level_is_directory);
}

#[tokio::test]
async fn a_destination_that_is_not_there_yet_clashes_with_nothing() {
    // ❗ Otherwise "paste into a folder I'm about to create" reads as a failure.
    let tree = FakeTree::new();

    let conflicts = scan_conflicts(&tree, &[item("a.txt", 1, false)], crate::app_path!("/not-yet"))
        .await
        .expect("a missing destination is not an error");

    assert!(conflicts.is_empty());
}

#[tokio::test]
async fn a_conflict_carries_both_sides_so_a_dialog_can_word_it() {
    let tree = FakeTree::new().with_dir("/dest", &[("a.txt", false, 99), ("keep", true, 0)]);

    let conflicts = scan_conflicts(
        &tree,
        &[
            item("a.txt", 1, false),
            item("keep", 0, true),
            item("new.txt", 7, false),
        ],
        crate::app_path!("/dest"),
    )
    .await
    .expect("the listing");

    assert_eq!(conflicts.len(), 2, "only the two taken names clash");
    let file = &conflicts[0];
    assert_eq!(file.source_path, "a.txt");
    assert_eq!(file.dest_path, "/dest/a.txt");
    assert_eq!((file.source_size, file.dest_size), (1, 99));
    assert!(!file.source_is_directory && !file.dest_is_directory);
    // A dir-onto-dir collision is a silent merge in the frontend, which reads
    // both flags to tell it from a real conflict.
    assert!(conflicts[1].source_is_directory && conflicts[1].dest_is_directory);
}

/// Every field on both sides lands where a conflict dialog reads it: a
/// destination with no size reported reads as zero rather than as unknown, the
/// two mtimes stay on their own sides, and a directory landing on a file keeps
/// the two flags apart (that pair is what tells a silent merge from a real
/// clash).
#[test]
fn the_pairing_maps_both_sides_field_by_field() {
    let mut sized = FileEntry::test_row("report.txt", "/dest/report.txt", false, false);
    sized.modified_at = Some(1_600_000_000);
    let mut folder_slot = FileEntry::test_row("Photos", "/dest/Photos", false, false);
    folder_slot.size = Some(12);
    let dest = [sized, folder_slot];

    let source = [
        SourceItemInfo {
            name: "report.txt".into(),
            size: 7,
            modified: Some(1_700_000_000),
            is_directory: false,
        },
        SourceItemInfo {
            name: "gone.txt".into(),
            size: 3,
            modified: None,
            is_directory: false,
        },
        SourceItemInfo {
            name: "Photos".into(),
            size: 0,
            modified: None,
            is_directory: true,
        },
    ];

    let conflicts = conflicts_against(&source, &dest);

    let names: Vec<&str> = conflicts.iter().map(|c| c.source_path.as_str()).collect();
    assert_eq!(
        names,
        ["report.txt", "Photos"],
        "unmatched names are silent, order follows the sources"
    );

    let file = &conflicts[0];
    assert_eq!(file.dest_path, "/dest/report.txt");
    assert_eq!(
        (file.source_size, file.dest_size),
        (7, 0),
        "an unreported destination size is zero"
    );
    assert_eq!(
        (file.source_modified, file.dest_modified),
        (Some(1_700_000_000), Some(1_600_000_000)),
        "each side keeps its own mtime"
    );

    let folder = &conflicts[1];
    assert!(folder.source_is_directory && !folder.dest_is_directory);
    assert_eq!(folder.dest_size, 12);
}

/// A destination name that differs from a source's only in Unicode form is the
/// same name to a person, and on a byte-exact share the copy would stand a
/// second one beside it, so the dialog has to hear about it. It names the entry
/// that's THERE, in its own spelling. A name differing in case is a separate
/// name, and an exact match wins over a look-alike.
#[test]
fn a_name_the_destination_spells_another_way_is_a_conflict() {
    let composed = FileEntry::test_row("caf\u{e9}.txt", "/dest/caf\u{e9}.txt", false, false);
    let cased = FileEntry::test_row("readme.md", "/dest/readme.md", false, false);
    let exact = FileEntry::test_row("r\u{e9}sz", "/dest/r\u{e9}sz", true, false);
    let look_alike = FileEntry::test_row("re\u{301}sz", "/dest/re\u{301}sz", true, false);
    let dest = [composed, cased, look_alike, exact];

    let source = [
        item("cafe\u{301}.txt", 1, false),
        item("README.md", 1, false),
        item("r\u{e9}sz", 0, true),
    ];

    let conflicts = conflicts_against(&source, &dest);

    let pairs: Vec<(&str, &str)> = conflicts
        .iter()
        .map(|c| (c.source_path.as_str(), c.dest_path.as_str()))
        .collect();
    assert_eq!(
        pairs,
        [
            ("cafe\u{301}.txt", "/dest/caf\u{e9}.txt"),
            ("r\u{e9}sz", "/dest/r\u{e9}sz"),
        ]
    );
}

#[test]
fn folding_an_empty_batch_is_all_zeroes_rather_than_a_panic() {
    let batch = fold_batch(Vec::new());

    assert_eq!(batch.aggregate.file_count, 0);
    assert_eq!(batch.aggregate.total_bytes, 0);
    assert!(!batch.aggregate.top_level_is_directory);
    assert!(batch.per_path.is_empty());
}

/// ❗ A symlinked directory is ONE entry, never a subtree to walk.
///
/// Following one double-counts the target (Android's `/sdcard` and
/// `/storage/emulated/0` are the same bytes) and a link that points at an
/// ancestor turns the scan into a hang. It also has to match what the app-side
/// walker already promises: `scan_preview.rs` skips the same shape, and
/// `scan_preview_preserves_symlink_semantics` is the cell that pins it there.
#[tokio::test]
async fn a_symlinked_directory_counts_as_one_entry_and_is_never_walked() {
    let tree = FakeTree::new()
        .with_dir("/src", &[("real.txt", false, 10)])
        .with_dir("/elsewhere", &[("a.bin", false, 500), ("b.bin", false, 700)])
        .with_symlinked_dir("/src", "elsewhere");

    let scan = scan_one(&tree, crate::app_path!("/src")).await.expect("the scan runs");

    assert_eq!(scan.dir_count, 1, "only `/src` itself is a directory here");
    assert_eq!(
        scan.file_count, 2,
        "the real file plus the link counted as the one entry it is"
    );
    assert_eq!(scan.total_bytes, 10, "the link's target contributes nothing");
    assert_eq!(
        tree.listings_of("/src/elsewhere"),
        0,
        "the walk must never list through a symlink"
    );
}

// ============================================================================
// The stop boundary
// ============================================================================

/// A big-enough tree to tell "stopped early" from "ran to the end".
fn stoppable_tree() -> FakeTree {
    FakeTree::new()
        .with_dir("/top", &[("a.txt", false, 1), ("b.txt", false, 2), ("deep", true, 0)])
        .with_dir("/top/deep", &[("c.txt", false, 4), ("d.txt", false, 8)])
}

/// The stop as a walk-driven backend receives it.
fn stop_from(signal: &Arc<crate::volume::scan_stop::TestScanStop>) -> ScanStop {
    ScanStop::new(Arc::clone(signal) as Arc<dyn ScanStopSignal>)
}

/// ❗ A cancelled scan comes back as `VolumeError::Cancelled`, ❌ never as a
/// partial `BatchScanResult`: a caller reads the totals as the size of the
/// transfer it is about to run.
#[tokio::test]
async fn a_stopped_walk_returns_cancelled_rather_than_a_short_total() {
    let tree = stoppable_tree();
    let signal = crate::volume::scan_stop::TestScanStop::already_stopping();
    let boundary = ScanBoundary::silent().stopping_at(stop_from(&signal));

    let outcome = scan_trees(&tree, &[crate::app_path!("/top").to_owned()], &boundary).await;

    assert!(
        matches!(outcome, Err(VolumeError::Cancelled(_))),
        "a stopped walk must say so; got {outcome:?}"
    );
}

/// The boundary sits BEFORE the listing round trip, which is the expensive part:
/// over a sleeping share, a boundary on the far side of one is a boundary the
/// user waits out.
#[tokio::test]
async fn a_stopped_walk_never_issues_the_listing_it_was_about_to() {
    let tree = stoppable_tree();
    let signal = crate::volume::scan_stop::TestScanStop::already_stopping();
    let boundary = ScanBoundary::silent().stopping_at(stop_from(&signal));

    let _ = scan_trees(&tree, &[crate::app_path!("/top").to_owned()], &boundary).await;

    assert_eq!(
        tree.listings_of("/top"),
        0,
        "the walk asked before listing, so nothing went to the far end"
    );
}

/// Cancel mid-walk: the boundary is per entry, so a stop that lands part-way
/// through doesn't have to wait for the tree to finish.
#[tokio::test]
async fn a_walk_stops_at_the_boundary_the_cancel_landed_on() {
    let tree = stoppable_tree();
    let signal = crate::volume::scan_stop::TestScanStop::new();
    let stop_after = Arc::clone(&signal);
    // Report-driven: the third entry the walk counts flips the signal, so the
    // walk must refuse at that same boundary.
    let trip = move |progress: ListingProgress| {
        if progress.files + progress.dirs >= 3 {
            stop_after.stop();
        }
    };
    let boundary = ScanBoundary::new(Some(&trip)).stopping_at(stop_from(&signal));

    let outcome = scan_trees(&tree, &[crate::app_path!("/top").to_owned()], &boundary).await;

    assert!(matches!(outcome, Err(VolumeError::Cancelled(_))), "got {outcome:?}");
    let counts = boundary.counts();
    assert_eq!(
        counts.files + counts.dirs,
        3,
        "the walk stopped where the cancel landed, not at the end of the tree"
    );
    assert_eq!(
        tree.listings_of("/top/deep"),
        0,
        "and never reached the nested directory"
    );
}

/// A paused walk stands still and then carries on to a complete, correct total:
/// Pause is not a slower Cancel.
#[tokio::test]
async fn a_paused_walk_resumes_and_still_reports_the_whole_tree() {
    let tree = stoppable_tree();
    let signal = crate::volume::scan_stop::TestScanStop::new();
    signal.pause();
    let resumer = Arc::clone(&signal);
    let released = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let released_flag = Arc::clone(&released);
    tokio::spawn(async move {
        // allowed-test-sleep: the resume must arrive while the walk is parked, and
        // the assertion below is that it did — a poll would race the thing it's
        // measuring.
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        released_flag.store(true, std::sync::atomic::Ordering::Release);
        resumer.resume();
    });

    let boundary = ScanBoundary::silent().stopping_at(stop_from(&signal));
    let scan = scan_trees(&tree, &[crate::app_path!("/top").to_owned()], &boundary)
        .await
        .expect("a resumed walk finishes");

    assert!(
        released.load(std::sync::atomic::Ordering::Acquire),
        "the walk must have parked until the resume, not run straight through"
    );
    assert_eq!(scan.aggregate.file_count, 4);
    assert_eq!(scan.aggregate.total_bytes, 15);
}

/// The single-path `scan_for_copy` body answers to nobody, and that is the
/// honest state: the trait method hands it no stop. Pinned so nobody reads the
/// silence as a walk ignoring one it was given.
#[tokio::test]
async fn the_single_path_body_has_no_stop_to_honor() {
    let tree = stoppable_tree();
    let scan = scan_one(&tree, crate::app_path!("/top")).await.expect("the walk");
    assert_eq!(scan.file_count, 4);
}

// ============================================================================
// A read that fails asks the owner, and runs again on its word
// ============================================================================

/// An owner that rides out every failure (`Again`), or none (`Fail`), or
/// stopped while it waited (`Stopped`), and notes what it was asked about.
struct Owner {
    answer: ScanReadNext,
    asked: Mutex<Vec<String>>,
}

impl Owner {
    fn answering(answer: ScanReadNext) -> Self {
        Self {
            answer,
            asked: Mutex::new(Vec::new()),
        }
    }
}

struct Judge<'a> {
    owner: &'a Owner,
    path: String,
}

impl ScanOutages for Owner {
    fn read<'a>(&'a self, path: &'a AppPath) -> Box<dyn ScanReadJudge + Send + 'a> {
        Box::new(Judge {
            owner: self,
            path: path.wire().into_owned(),
        })
    }
}

impl ScanReadJudge for Judge<'_> {
    fn after_failure<'a>(
        &'a mut self,
        _error: &'a VolumeError,
    ) -> Pin<Box<dyn Future<Output = ScanReadNext> + Send + 'a>> {
        self.owner.asked.lock_ignore_poison().push(self.path.clone());
        let answer = self.owner.answer;
        Box::pin(async move { answer })
    }
}

/// A drop in the middle of the walk, at the top stat and at a deep listing:
/// the owner waits it out, the read runs again, and the walk carries on from
/// the directory it was listing. Every entry is counted and recorded exactly
/// once, the same totals a walk with no drop gets.
#[tokio::test]
async fn a_read_the_owner_rides_out_runs_again_and_counts_each_entry_once() {
    use crate::testing::scan_recording::ScanRecording;

    let shape = || {
        FakeTree::new()
            .with_dir("/top", &[("a.txt", false, 10), ("sub", true, 0), ("z.txt", false, 3)])
            .with_dir("/top/sub", &[("b.txt", false, 5), ("deeper", true, 0)])
            .with_dir("/top/sub/deeper", &[("c.txt", false, 7)])
    };
    let paths = [crate::app_path!("/top").to_owned()];
    let clean_recording = Arc::new(ScanRecording::default());
    let clean_boundary =
        ScanBoundary::silent().recording_to(Arc::clone(&clean_recording) as Arc<dyn crate::volume::ScanRecorder>);
    let clean = scan_trees(&shape(), &paths, &clean_boundary)
        .await
        .expect("the clean walk");

    let tree = shape().dropping_at("/top").dropping_at("/top/sub");
    let owner = Owner::answering(ScanReadNext::Again);
    let recording = Arc::new(ScanRecording::default());
    let boundary = ScanBoundary::silent()
        .recording_to(Arc::clone(&recording) as Arc<dyn crate::volume::ScanRecorder>)
        .waiting_out(&owner);
    let batch = scan_trees(&tree, &paths, &boundary)
        .await
        .expect("the walk rides the drops out");

    assert_eq!(
        *owner.asked.lock_ignore_poison(),
        vec!["/top".to_string(), "/top/sub".to_string()],
        "the owner judged the top stat's drop and the deep listing's"
    );
    assert_eq!(batch.aggregate.file_count, clean.aggregate.file_count);
    assert_eq!(batch.aggregate.dir_count, clean.aggregate.dir_count);
    assert_eq!(batch.aggregate.total_bytes, clean.aggregate.total_bytes);
    assert_eq!(
        boundary.counts(),
        clean_boundary.counts(),
        "the running tally counts no entry twice"
    );
    assert_eq!(
        recording.sorted(),
        clean_recording.sorted(),
        "the tree records no entry twice and skips none"
    );
    assert_eq!(
        tree.listings_of("/top"),
        1,
        "the walk went on from the level it was on, never from the top"
    );
    assert_eq!(tree.listings_of("/top/sub"), 2, "the dropped listing ran again");
}

/// An owner that won't wait (the error isn't an outage, or the wait gave up)
/// leaves the read's own error to end the walk, and one that stopped while it
/// waited ends it as a stopped scan.
#[tokio::test]
async fn a_read_the_owner_does_not_ride_out_ends_the_walk() {
    let dropping_tree = || {
        FakeTree::new()
            .with_dir("/top", &[("sub", true, 0)])
            .with_dir("/top/sub", &[("b.txt", false, 5)])
            .dropping_at("/top/sub")
    };
    let owner = Owner::answering(ScanReadNext::Fail);
    let boundary = ScanBoundary::silent().waiting_out(&owner);
    let error = scan_trees(&dropping_tree(), &[crate::app_path!("/top").to_owned()], &boundary)
        .await
        .unwrap_err();
    assert!(matches!(error, VolumeError::DeviceDisconnected(_)), "got {error:?}");
    assert_eq!(owner.asked.lock_ignore_poison().len(), 1);

    let owner = Owner::answering(ScanReadNext::Stopped);
    let boundary = ScanBoundary::silent().waiting_out(&owner);
    let error = scan_trees(&dropping_tree(), &[crate::app_path!("/top").to_owned()], &boundary)
        .await
        .unwrap_err();
    assert!(matches!(error, VolumeError::Cancelled(_)), "got {error:?}");
}

/// A source whose listings never answer: a read waiting on something slow (a
/// restic repo's index load). Each listing stops the scan's owner as it goes
/// in, so the stop lands while the walk stands INSIDE a listing.
struct StuckListings {
    signal: Arc<crate::volume::scan_stop::TestScanStop>,
    abandons: bool,
}

impl ScanSource for StuckListings {
    fn scan_stat<'a>(&'a self, path: &'a AppPath) -> Walking<'a, FileEntry> {
        Box::pin(async move {
            Ok(FileEntry::new(
                app_name!("top").to_owned(),
                path.to_owned(),
                true,
                false,
            ))
        })
    }

    fn scan_list<'a>(&'a self, _path: &'a AppPath) -> Walking<'a, Vec<FileEntry>> {
        Box::pin(async move {
            self.signal.stop();
            std::future::pending().await
        })
    }

    fn abandons_reads_on_stop(&self) -> bool {
        self.abandons
    }
}

/// A source that may drop a read mid-flight answers a Cancel that lands while
/// it waits inside one, instead of after the read: a restic listing can wait
/// minutes on an index load.
#[tokio::test]
async fn a_walk_that_may_abandon_a_listing_stops_inside_it() {
    let signal = crate::volume::scan_stop::TestScanStop::new();
    let source = StuckListings {
        signal: Arc::clone(&signal),
        abandons: true,
    };
    let boundary = ScanBoundary::silent().stopping_at(stop_from(&signal));

    let outcome = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        scan_trees(&source, &[crate::app_path!("/top").to_owned()], &boundary),
    )
    .await
    .expect("the stop ends the listing it landed in");

    assert!(matches!(outcome, Err(VolumeError::Cancelled(_))), "got {outcome:?}");
}

/// ❗ The default never drops a listing in flight: on a phone that's a USB
/// transaction cut in half, which wedges the device. A stop then waits for the
/// listing and lands at the next boundary.
#[tokio::test]
async fn a_walk_that_may_not_abandon_a_listing_waits_it_out() {
    let signal = crate::volume::scan_stop::TestScanStop::new();
    let source = StuckListings {
        signal: Arc::clone(&signal),
        abandons: false,
    };
    let boundary = ScanBoundary::silent().stopping_at(stop_from(&signal));

    let outcome = tokio::time::timeout(
        std::time::Duration::from_millis(300),
        scan_trees(&source, &[crate::app_path!("/top").to_owned()], &boundary),
    )
    .await;

    assert!(outcome.is_err(), "the listing was left to answer: {outcome:?}");
}

/// ❗ A listed name that isn't one plain name never reaches a join that would climb (`..`)
/// or walk into another folder (`a/b`). Re-pinned where the row is built: a typed
/// `FileEntry` can't hold such a name, so the row door refuses it (`NotARow::Name`, which a
/// backend's listing skips and counts), and the walk's own refusal (`child_of`'s typed
/// `InvalidName`) stays behind it as defense in depth. A `\` is a name character under a
/// POSIX or scheme folder on every host.
#[tokio::test]
async fn a_listed_name_that_is_no_plain_name_fails_the_walk_typed() {
    let top = crate::app_path!("/top");
    for hostile in ["..", "a/b", "."] {
        let row = FileEntry::from_listed_text(hostile, &format!("/top/{hostile}"), true, false);
        assert!(
            matches!(row, Err(crate::entry::NotARow::Name(_))),
            "{hostile:?}: {row:?}"
        );
        let joined = child_of(&ListedFolder::new(top), top, hostile);
        assert!(
            matches!(joined, Err(VolumeError::InvalidName(_))),
            "{hostile:?}: {joined:?}"
        );
    }
    let tree = FakeTree::new()
        .with_dir("sftp://test_user_1@nas:22/srv", &[("a\\b", false, 7)])
        .with_dir("/top", &[("c:d", false, 5)]);
    let boundary = ScanBoundary::silent();
    let remote = scan_tree(&tree, crate::app_path!("sftp://test_user_1@nas:22/srv"), &boundary).await;
    assert_eq!(remote.map(|scan| scan.total_bytes).ok(), Some(7));
    let local = scan_tree(&tree, crate::app_path!("/top"), &boundary).await;
    assert_eq!(local.map(|scan| scan.total_bytes).ok(), Some(5));
}

/// A relative top (a local engine hands its backend `src/album`) has no app-path twin to
/// join under, so its children join as `Path::join` joined them, ❌ never a refusal.
#[tokio::test]
#[cfg(unix)]
async fn a_relative_top_walks_its_children_as_before() {
    let tree = FakeTree::new()
        .with_dir("src/album", &[("inner", true, 0), ("a.txt", false, 3)])
        .with_dir("src/album/inner", &[]);

    let scan = scan_tree(
        &tree,
        &AppPath::from_listed_row("src/album").expect("a row"),
        &ScanBoundary::silent(),
    )
    .await
    .expect("the walk");

    assert_eq!((scan.file_count, scan.dir_count, scan.total_bytes), (1, 2, 3));
    assert_eq!(tree.listings_of("src/album/inner"), 1);
}

/// A refused name says which folder listed it, deep in the tree: the technical details name
/// the name AND the folder, and a log line marks both. Re-pinned where the row is built: a
/// typed `FileEntry` can't hold `a/b`, so no listing hands the walk one (the row door refuses
/// it first), and the walk's refusal is pinned at `child_of`, its defense in depth.
#[tokio::test]
async fn a_refused_listed_name_names_the_folder_that_listed_it() {
    use crate::log_error::LogError;
    use crate::log_private::{LogPrivate, RESERVED};

    let row = FileEntry::from_listed_text("a/b", "/top/deep/a/b", false, false);
    assert!(matches!(row, Err(crate::entry::NotARow::Name(_))), "{row:?}");
    let deep = crate::app_path!("/top/deep");
    let outcome = child_of(&ListedFolder::new(deep), deep, "a/b");

    let Err(error @ VolumeError::InvalidName(_)) = outcome else {
        panic!("a refusal: {outcome:?}");
    };
    assert_eq!(
        error.to_string(),
        "Name not usable at the destination: not a single filename: \"a/b\", listed in \"/top/deep\""
    );
    let logged = LogError(&error).to_string();
    for span in [
        format!("{:?}", LogPrivate::name("a/b")),
        format!("{:?}", LogPrivate::dir_path("/top/deep")),
    ] {
        assert!(logged.contains(&span), "{logged:?} lacks {span:?}");
    }
    let plain: String = logged.chars().filter(|c| !RESERVED.contains(c)).collect();
    assert_eq!(plain, error.to_string());
}

/// The walk asks for the top folder as the caller spelled it, and for each child folder
/// at the app path's own `join`: a trailing `/` doesn't double, a `.` name in the top is
/// gone from every path below it (the `Path::join` the walk used to do carried
/// `/dot/./sub` down), and a scheme folder takes the name after a `/`.
#[tokio::test]
async fn the_walk_lists_each_child_folder_under_the_folder_as_joined() {
    let tree = FakeTree::new()
        .with_dir("/top/", &[("sub", true, 0)])
        .with_dir("/top/sub", &[])
        .with_dir("/dot/.", &[("sub", true, 0)])
        .with_dir("/dot/sub", &[])
        .with_dir("sftp://test_user_1@nas:22/srv", &[("sub", true, 0)])
        .with_dir("sftp://test_user_1@nas:22/srv/sub", &[]);

    let boundary = ScanBoundary::silent();
    for top in ["/top/", "/dot/.", "sftp://test_user_1@nas:22/srv"] {
        scan_tree(&tree, &AppPath::from_listed_row(top).expect("a row"), &boundary)
            .await
            .expect(top);
    }

    assert_eq!(
        *tree.asked.lock_ignore_poison(),
        vec![
            "/top/",
            "/top/sub",
            "/dot/.",
            "/dot/sub",
            "sftp://test_user_1@nas:22/srv",
            "sftp://test_user_1@nas:22/srv/sub",
        ]
    );
}

/// A source name holding an escape-range code point as text names the destination's entry of
/// that same text, though each side spells it in its own alphabet (#1244): the copy lands on
/// that entry, so the dialog has to hear about it, in both directions. A raw byte is no text,
/// so it meets nothing.
#[test]
fn a_name_the_other_alphabet_spells_is_the_same_name() {
    use crate::app_path::{AppNameBuf, Namer};
    let spelled = |namer| {
        let name = AppNameBuf::from_native_text("x\u{10FEFF}.txt", namer).expect("a plain name");
        name.wire().into_owned()
    };
    for (from, to) in [(Namer::Bytes, Namer::Units), (Namer::Units, Namer::Bytes)] {
        let dest_path = format!("/dest/{}", spelled(to));
        let dest = [FileEntry::test_row(spelled(to), &dest_path, false, false)];

        let conflicts = conflicts_against(
            &[item(&spelled(from), 1, false), item("x\u{10FEFF}.txt", 1, false)],
            &dest,
        );

        let pairs: Vec<(&str, &str)> = conflicts
            .iter()
            .map(|c| (c.source_path.as_str(), c.dest_path.as_str()))
            .collect();
        assert_eq!(
            pairs,
            [(spelled(from).as_str(), dest_path.as_str())],
            "{from:?} to {to:?}"
        );
    }
}

/// Sizes an archive or a server claims can add up past 2^64, and a sum that wrapped
/// round to a small one would pass every space check.
#[tokio::test]
async fn sizes_that_add_up_past_what_a_number_holds_never_wrap_round() {
    const HALF: u64 = 1 << 63;
    let tree = FakeTree::new().with_dir("/top", &[("a", false, HALF), ("b", false, HALF)]);
    let scan = scan_tree(&tree, crate::app_path!("/top"), &ScanBoundary::silent())
        .await
        .expect("scans");
    assert_eq!((scan.total_bytes, scan.dedup_bytes), (u64::MAX, u64::MAX));
}

/// "Only some files" (#707): what the filter leaves out is neither counted nor recorded, at any
/// depth, and tallied once per file. Folders and links keep their own rules.
#[tokio::test]
async fn a_walk_of_only_some_files_tallies_what_it_leaves_out() {
    use crate::copy_filter::CopyFilter;
    use crate::name_filter::NameFilter;
    use crate::os_junk_files::OsJunkFiles;
    use crate::testing::scan_recording::{Recorded, ScanRecording};
    use crate::volume::{LeftOutFiles, ScanLeavesOut};

    let tree = FakeTree::new()
        .with_dir(
            "/top",
            &[
                ("a.jpg", false, 10),
                ("notes.txt", false, 100),
                (".DS_Store", false, 1_000),
                ("sub", true, 0),
                ("empty.txt", true, 0),
            ],
        )
        .with_dir("/top/sub", &[("b.JPG", false, 5), ("c.txt", false, 100)])
        .with_dir("/top/empty.txt", &[("d.txt", false, 100)])
        .with_symlinked_dir("/top", "link.jpg")
        .with_symlinked_dir("/top", "link");
    let recording = Arc::new(ScanRecording::default());
    let leaves_out = ScanLeavesOut::from(LeftOutFiles {
        os_junk: OsJunkFiles::Skip,
        filter: CopyFilter::of(&NameFilter {
            include: vec!["*.jpg".into()],
            exclude: vec![],
        }),
    });
    let boundary = ScanBoundary::silent()
        .recording_to(Arc::clone(&recording) as Arc<dyn crate::volume::ScanRecorder>)
        .leaving_out(leaves_out.clone());

    let batch = scan_trees(&tree, &[crate::app_path!("/top").to_owned()], &boundary)
        .await
        .expect("the batch");

    assert_eq!(batch.aggregate.file_count, 3, "a.jpg, b.JPG, and link.jpg");
    assert_eq!(batch.aggregate.total_bytes, 15);
    assert_eq!(
        leaves_out.left_out_by_filter(),
        4,
        "notes.txt, c.txt, d.txt, and link; ❌ not the junk file"
    );
    assert_eq!(
        recording.sorted(),
        vec![
            Recorded::dir("/top"),
            Recorded::dir("/top/empty.txt"),
            Recorded::dir("/top/sub"),
            Recorded::file("/top/a.jpg", 10),
            Recorded::file("/top/link.jpg", 0),
            Recorded::file("/top/sub/b.JPG", 5),
        ]
    );
}
