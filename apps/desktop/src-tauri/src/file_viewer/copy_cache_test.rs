//! Tests for the kept copies (`copy_cache.rs`): the core on a clock the test moves, and the one
//! entry point the viewer and Quick Look share.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::testing::app_path_of_wire;

use super::super::ViewerError;
use super::super::pending_open::PendingOpen;
use super::super::source_stamp::SourceStamp;
use super::{CopyCache, CopyKey, SharedCopies, TTL, budget_for};
use crate::file_system::volume::InMemoryVolume;
use crate::file_viewer::host::pulls::{PreviewTemp, TempRemoval};

/// A copy whose temp file is real (so a reuse finds it) and whose removal flips `removed`.
struct TestCopy {
    removed: Arc<AtomicBool>,
    _dir: tempfile::TempDir,
}

impl TestCopy {
    fn is_removed(&self) -> bool {
        self.removed.load(Ordering::Relaxed)
    }
}

#[derive(Debug)]
struct FlagOnDrop(Arc<AtomicBool>);
impl TempRemoval for FlagOnDrop {}
impl Drop for FlagOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

fn a_copy() -> (PreviewTemp, TestCopy) {
    let dir = tempfile::tempdir().expect("temp dir");
    let file: PathBuf = dir.path().join("a.jpg");
    std::fs::write(&file, b"x").expect("seed");
    let removed = Arc::new(AtomicBool::new(false));
    let temp = PreviewTemp::unkeyed(file, Box::new(FlagOnDrop(Arc::clone(&removed))));
    (temp, TestCopy { removed, _dir: dir })
}

fn key(path: &str) -> CopyKey {
    CopyKey::new("mtp-1", path, SourceStamp::of(10, Some(1_700_000_000), None))
}

const ROOMY: u64 = 1_000_000;

/// Inserts a copy under `key` and lets its holder go at `now`.
fn shown_then_left(cache: &mut CopyCache, key: &CopyKey, size: u64, now: Instant) -> TestCopy {
    let (temp, probe) = a_copy();
    let (held, released) = cache.insert(key.clone(), temp, size, ROOMY).expect("fits");
    drop(released);
    drop(cache.release(key, held.id, now));
    probe
}

/// Takes the kept copy under `key` and lets it go again at `now`.
fn reused_then_left(cache: &mut CopyCache, key: &CopyKey, now: Instant) {
    let held = cache.take(key).expect("kept");
    drop(cache.release(key, held.id, now));
}

#[test]
fn going_back_within_two_minutes_reuses_the_copy() {
    let mut cache = CopyCache::default();
    let start = Instant::now();
    let a = key("/DCIM/a.jpg");
    let probe = shown_then_left(&mut cache, &a, 10, start);

    drop(cache.expire(start + TTL - Duration::from_secs(1)));
    assert!(cache.take(&a).is_some(), "still kept just before its time runs out");
    assert!(!probe.is_removed());
}

#[test]
fn an_idle_copy_goes_two_minutes_after_its_last_use() {
    let mut cache = CopyCache::default();
    let start = Instant::now();
    let a = key("/DCIM/a.jpg");
    let probe = shown_then_left(&mut cache, &a, 10, start);

    assert_eq!(
        cache.next_deadline(),
        Some(start + TTL),
        "the one timer aims at its deadline"
    );
    drop(cache.expire(start + TTL));
    assert!(probe.is_removed(), "its temp is removed");
    assert!(!cache.holds(&a));
    assert_eq!(cache.next_deadline(), None, "nothing left to wait for");
}

#[test]
fn a_held_copy_never_expires_and_its_time_starts_when_its_last_holder_lets_go() {
    let mut cache = CopyCache::default();
    let start = Instant::now();
    let a = key("/DCIM/a.jpg");
    let (temp, probe) = a_copy();
    let (held, _) = cache.insert(a.clone(), temp, 10, ROOMY).expect("fits");
    let second = cache.take(&a).expect("a second holder");

    drop(cache.expire(start + TTL * 10));
    assert!(cache.holds(&a), "held for twenty minutes, still kept");
    assert_eq!(cache.next_deadline(), None, "no deadline while it's held");

    drop(cache.release(&a, held.id, start + TTL * 10));
    assert_eq!(cache.next_deadline(), None, "one holder is still on it");

    let left_at = start + TTL * 11;
    drop(cache.release(&a, second.id, left_at));
    drop(cache.expire(left_at + TTL - Duration::from_secs(1)));
    assert!(
        !probe.is_removed(),
        "its two minutes start when the last holder lets go"
    );
    drop(cache.expire(left_at + TTL));
    assert!(probe.is_removed());
}

#[test]
fn reusing_a_copy_resets_its_two_minutes() {
    let mut cache = CopyCache::default();
    let start = Instant::now();
    let a = key("/DCIM/a.jpg");
    let probe = shown_then_left(&mut cache, &a, 10, start);

    let back_at = start + Duration::from_secs(90);
    reused_then_left(&mut cache, &a, back_at);

    drop(cache.expire(start + TTL));
    assert!(!probe.is_removed(), "the reuse moved its deadline");
    assert_eq!(cache.next_deadline(), Some(back_at + TTL));
}

#[test]
fn a_changed_source_misses() {
    let mut cache = CopyCache::default();
    let a = key("/DCIM/a.jpg");
    let _probe = shown_then_left(&mut cache, &a, 10, Instant::now());

    let rewritten = CopyKey::new("mtp-1", "/DCIM/a.jpg", SourceStamp::of(10, Some(1_700_000_999), None));
    assert!(cache.take(&rewritten).is_none(), "a new modified time is a new file");
    let archive_changed = CopyKey::new(
        "root",
        "/x/photos.zip/a.jpg",
        SourceStamp::of(10, Some(1), Some((500, 1_700_000_999))),
    );
    let archive_was = CopyKey::new(
        "root",
        "/x/photos.zip/a.jpg",
        SourceStamp::of(10, Some(1), Some((500, 1))),
    );
    assert_ne!(
        archive_changed, archive_was,
        "a rewritten archive changes its entries' keys"
    );
}

#[test]
fn past_the_budget_the_least_recently_used_idle_copy_goes_first() {
    let mut cache = CopyCache::default();
    let now = Instant::now();
    let (a, b, c) = (key("/a.jpg"), key("/b.jpg"), key("/c.jpg"));
    let probe_a = shown_then_left(&mut cache, &a, 40, now);
    let probe_b = shown_then_left(&mut cache, &b, 40, now);
    // Going back to `a` makes `b` the least recently used.
    reused_then_left(&mut cache, &a, now);

    let (temp, _probe_c) = a_copy();
    let (_held, released) = cache.insert(c.clone(), temp, 40, 100).expect("fits");
    drop(released);

    assert!(probe_b.is_removed(), "the least recently used goes");
    assert!(!probe_a.is_removed());
    assert_eq!(cache.total_bytes(), 80);
}

#[test]
fn a_held_copy_is_never_evicted_for_room() {
    let mut cache = CopyCache::default();
    let (a, b) = (key("/a.jpg"), key("/b.jpg"));
    let (temp_a, probe_a) = a_copy();
    let (_held_a, _) = cache.insert(a.clone(), temp_a, 60, 100).expect("fits");
    let (temp_b, _probe_b) = a_copy();
    let (_held_b, released) = cache.insert(b, temp_b, 60, 100).expect("fits");
    drop(released);

    assert!(!probe_a.is_removed(), "a held copy stays over the budget");
}

#[test]
fn a_copy_bigger_than_the_whole_budget_isnt_kept() {
    let mut cache = CopyCache::default();
    let (temp, probe) = a_copy();
    let refused = cache.insert(key("/huge.mov"), temp, 101, 100);
    assert!(refused.is_err(), "handed back to go with its holder");
    assert!(!probe.is_removed(), "still the caller's to show");
    assert_eq!(cache.total_bytes(), 0);
}

#[test]
fn a_copy_whose_temp_went_missing_misses() {
    let mut cache = CopyCache::default();
    let a = key("/DCIM/a.jpg");
    let (temp, _probe) = a_copy();
    let file = temp.temp_file.clone();
    let (held, _) = cache.insert(a.clone(), temp, 10, ROOMY).expect("fits");
    drop(cache.release(&a, held.id, Instant::now()));
    std::fs::remove_file(&file).expect("remove by hand");

    assert!(cache.take(&a).is_none());
    assert_eq!(cache.total_bytes(), 0);
}

#[test]
fn a_holder_of_a_replaced_copy_lets_go_of_nothing() {
    let mut cache = CopyCache::default();
    let a = key("/DCIM/a.jpg");
    let (temp, _probe) = a_copy();
    let file = temp.temp_file.clone();
    let (stale, _) = cache.insert(a.clone(), temp, 10, ROOMY).expect("fits");
    std::fs::remove_file(&file).expect("remove by hand");
    assert!(cache.take(&a).is_none(), "the missing copy is dropped");
    let (temp, fresh_probe) = a_copy();
    let (_fresh, _) = cache.insert(a.clone(), temp, 10, ROOMY).expect("fits");

    drop(cache.release(&a, stale.id, Instant::now()));

    assert_eq!(cache.next_deadline(), None, "the fresh copy is still held");
    drop(cache.expire(Instant::now() + TTL * 2));
    assert!(!fresh_probe.is_removed());
}

#[test]
fn quitting_lets_go_of_every_copy() {
    let mut cache = CopyCache::default();
    let probe = shown_then_left(&mut cache, &key("/a.jpg"), 10, Instant::now());
    drop(cache.clear());
    assert!(probe.is_removed());
    assert_eq!(cache.total_bytes(), 0);
}

#[test]
fn the_budget_is_the_smaller_of_one_percent_of_the_drive_and_ten_percent_of_its_free_space() {
    // A 1 TB drive with 500 GB free: 10 GB (1% of the drive).
    assert_eq!(budget_for(1_000_000_000_000, 500_000_000_000), 10_000_000_000);
    // The same drive with 20 GB free: 2 GB (10% of free).
    assert_eq!(budget_for(1_000_000_000_000, 20_000_000_000), 2_000_000_000);
}

// The entry point, over a volume the OS can't open.

/// F3's limit (the viewer's preview cap).
const VIEWER_LIMIT: u64 = super::super::materialize::PREVIEW_CAP_BYTES;
/// A Quick Look limit below the file the tests copy.
const LOW_LIMIT: u64 = 100;

/// Registers a volume the OS can't open (standing in for a phone or a server) under `id`,
/// holding one `photo.txt` of 500 bytes, and returns it with that file's path.
fn a_phone(id: &str) -> (Arc<InMemoryVolume>, AppPathBuf) {
    use crate::file_system::volume::Volume as _;
    use crate::file_system::volume::manager::get_volume_manager;

    let root = format!("mtp://{id}/1");
    let volume = Arc::new(InMemoryVolume::new("Phone").with_root(&root));
    let path = format!("{root}/photo.txt");
    tauri::async_runtime::block_on(volume.create_file(
        AppPath::from_normalized(&path).expect("a canonical app path"),
        &[7u8; 500],
    ))
    .expect("seed the file");
    get_volume_manager().register(&cmdr_fs::testing::test_volume_id(id), volume.clone());
    (volume, app_path_of_wire(&path))
}

fn copy_out(
    copies: &'static SharedCopies,
    path: &AppPath,
    volume_id: &str,
    dir: &Path,
    limit: u64,
) -> Result<Option<PreviewTemp>, ViewerError> {
    copies.copy_out(path, volume_id, dir, limit, &PendingOpen::new(), None)
}

/// The pulls `dir` holds: each one is its own subdir.
fn pulls_in(dir: &Path) -> usize {
    cmdr_fs::dir_read::read_dir(dir).map(|it| it.count()).unwrap_or(0)
}

#[test]
fn either_caller_reuses_the_copy_the_other_made_without_a_pull() {
    let (_volume, path) = a_phone("kept-copy-shared");
    let extract = tempfile::tempdir().expect("extract dir");
    let copies = SharedCopies::leaked();

    // Quick Look first (its limit is the file's size here), then F3 on the same file.
    let quick_look = copy_out(copies, &path, "kept-copy-shared", extract.path(), 500)
        .expect("copies")
        .expect("a copy");
    let shown = quick_look.temp_file.clone();
    drop(quick_look);
    let viewer = copy_out(copies, &path, "kept-copy-shared", extract.path(), VIEWER_LIMIT)
        .expect("copies")
        .expect("a copy");
    assert_eq!(viewer.temp_file, shown, "F3 opens Quick Look's copy");
    assert!(
        viewer.is_copy_of(&path, "kept-copy-shared"),
        "keyed, so the window's view switch shares it"
    );

    // And back: Quick Look on the copy F3 holds.
    let again = copy_out(copies, &path, "kept-copy-shared", extract.path(), 500)
        .expect("copies")
        .expect("a copy");
    assert_eq!(again.temp_file, shown, "Quick Look shows F3's copy");
    assert_eq!(pulls_in(extract.path()), 1, "one pull for all three");
}

#[test]
fn a_viewer_sessions_drop_starts_the_copys_two_minutes() {
    let (_volume, path) = a_phone("kept-copy-session-drop");
    let extract = tempfile::tempdir().expect("extract dir");
    let copies = SharedCopies::leaked();

    // A view switch holds the copy from two sessions through an `Arc`, as the viewer does.
    let first = Arc::new(
        copy_out(copies, &path, "kept-copy-session-drop", extract.path(), VIEWER_LIMIT)
            .expect("copies")
            .expect("a copy"),
    );
    let second = Arc::clone(&first);
    let file = first.temp_file.clone();
    assert_eq!(copies.next_deadline(), None, "no deadline while a session holds it");

    drop(first);
    assert_eq!(copies.next_deadline(), None, "one session still holds it");
    let before = Instant::now();
    drop(second);
    let deadline = copies.next_deadline().expect("the last session's drop starts its time");
    assert!(deadline >= before + TTL, "two minutes from the drop");
    assert!(file.exists(), "kept, not removed, when the session goes");

    copies.expire_as_of(deadline - Duration::from_secs(1));
    assert!(file.exists(), "still kept just before its time runs out");
    copies.expire_as_of(deadline);
    assert!(!file.exists(), "removed once its two minutes ran out");
}

#[test]
fn a_changed_source_pulls_fresh() {
    let (volume, path) = a_phone("kept-copy-changed");
    let extract = tempfile::tempdir().expect("extract dir");
    let copies = SharedCopies::leaked();
    let first = copy_out(copies, &path, "kept-copy-changed", extract.path(), VIEWER_LIMIT)
        .expect("copies")
        .expect("a copy");
    let first_file = first.temp_file.clone();
    drop(first);

    // Same size, a new modified time: what a re-saved file on a phone looks like.
    volume.set_modified_at(&*path, Some(1_800_000_000));
    let again = copy_out(copies, &path, "kept-copy-changed", extract.path(), VIEWER_LIMIT)
        .expect("copies")
        .expect("a copy");

    assert_ne!(again.temp_file, first_file, "a fresh pull");
    assert_eq!(pulls_in(extract.path()), 2);
}

#[test]
fn a_lower_limit_still_refuses_a_file_the_higher_one_kept() {
    let (_volume, path) = a_phone("kept-copy-limit");
    let extract = tempfile::tempdir().expect("extract dir");
    let copies = SharedCopies::leaked();
    let viewer = copy_out(copies, &path, "kept-copy-limit", extract.path(), VIEWER_LIMIT)
        .expect("copies")
        .expect("a copy");

    let quick_look = copy_out(copies, &path, "kept-copy-limit", extract.path(), LOW_LIMIT);

    assert!(
        matches!(
            quick_look,
            Err(ViewerError::TooLargeToPreview {
                size: 500,
                cap: LOW_LIMIT
            })
        ),
        "got {quick_look:?}"
    );
    drop(viewer);
}

#[test]
fn a_stale_request_answers_cancelled_even_with_a_kept_copy() {
    let (_volume, path) = a_phone("kept-copy-stale");
    let extract = tempfile::tempdir().expect("extract dir");
    let copies = SharedCopies::leaked();
    drop(copy_out(copies, &path, "kept-copy-stale", extract.path(), VIEWER_LIMIT));

    let cancelled = AtomicBool::new(true);
    let got = copies.copy_out(
        &path,
        "kept-copy-stale",
        extract.path(),
        VIEWER_LIMIT,
        &PendingOpen::new(),
        Some(&cancelled),
    );

    assert!(matches!(got, Err(ViewerError::Cancelled)), "got {got:?}");
}
