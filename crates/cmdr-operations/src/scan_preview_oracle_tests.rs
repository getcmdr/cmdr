//! Integration tests for the fresh-listing oracle wired into `run_volume_scan_preview`.
//!
//! These exercise `run_oracle_aware_batch_scan` directly (the function called by
//! `run_volume_scan_preview` once it's inside its async block). Skipping the
//! Tauri `AppHandle` plumbing keeps the tests focused on the
//! oracle-hit-vs-miss-vs-mid-walk decisions.

use cmdr_fs::app_path;
use cmdr_fs::app_path::AppPath;
use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::testing::test_volume_id;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

use super::scan_preview::run_oracle_aware_batch_scan;
use crate::host::testing::PaneListings;
use cmdr_fs::entry::FileEntry;
use cmdr_fs::volume::{
    BatchScanResult, CopyScanResult, InMemoryVolume, LeftOutFiles, ScanLeavesOut, Volume, VolumeError, VolumeId,
    WatchCoverage,
};
use cmdr_listing::testing::{TestListing, TestListingGuard};

/// Wraps an `InMemoryVolume` and counts `list_directory` calls so tests can
/// assert that the oracle short-circuited or fell through.
///
/// `watched` is the test-only `listing_watch_coverage` override. Each test flips
/// it independently — the panes' oracle reads it through the `Volume` trait, so
/// each test shows the panes the wrapper (`PaneListings::show_volume`).
struct CountingWatchedVolume {
    inner: InMemoryVolume,
    watched: AtomicBool,
    list_dir_calls: AtomicUsize,
}

impl CountingWatchedVolume {
    fn new(name: &str, watched: bool) -> Self {
        Self {
            inner: InMemoryVolume::new(name),
            watched: AtomicBool::new(watched),
            list_dir_calls: AtomicUsize::new(0),
        }
    }

    #[allow(dead_code, reason = "Kept for future tests that flip the watcher mid-scan.")]
    fn set_watched(&self, v: bool) {
        self.watched.store(v, Ordering::Relaxed);
    }

    fn list_dir_count(&self) -> usize {
        self.list_dir_calls.load(Ordering::Relaxed)
    }
}

impl Volume for CountingWatchedVolume {
    cmdr_fs::plain_volume_answers!(plain =>
        delete_directory, resolved_path, backend_kind, links_land_last, listings_end_early, node_identity,
        reached_node, supports_local_fs_access, tells_links_apart, undecided_folder, unlisted_files,
        create_directory_errors_on_existing_dir, flush_writes, unknown_length_files,
    );
    fn name(&self) -> &str {
        self.inner.name()
    }
    fn root(&self) -> &AppPath {
        self.inner.root()
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn list_directory<'a>(
        &'a self,
        path: &'a AppPath,
        on_progress: Option<&'a (dyn Fn(cmdr_fs::volume::ListingProgress) + Sync)>,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<FileEntry>, VolumeError>> + Send + 'a>> {
        self.list_dir_calls.fetch_add(1, Ordering::Relaxed);
        self.inner.list_directory(path, on_progress)
    }

    fn get_metadata<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<FileEntry, VolumeError>> + Send + 'a>> {
        self.inner.get_metadata(path)
    }

    fn exists<'a>(&'a self, path: &'a AppPath) -> Pin<Box<dyn Future<Output = bool> + Send + 'a>> {
        self.inner.exists(path)
    }

    fn is_directory<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<bool, VolumeError>> + Send + 'a>> {
        self.inner.is_directory(path)
    }

    fn listing_watch_coverage(&self, _path: &AppPath) -> WatchCoverage {
        if self.watched.load(Ordering::Relaxed) {
            WatchCoverage::EveryWriter
        } else {
            WatchCoverage::None
        }
    }

    fn scan_for_copy<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<CopyScanResult, VolumeError>> + Send + 'a>> {
        self.inner.scan_for_copy(path)
    }

    fn scan_for_copy_batch_with_boundary<'a>(
        &'a self,
        paths: &'a [AppPathBuf],
        boundary: &'a cmdr_fs::volume::ScanBoundary<'a>,
    ) -> Pin<Box<dyn Future<Output = Result<BatchScanResult, VolumeError>> + Send + 'a>> {
        // Reuse the default trait implementation by calling through self.inner.
        // The inner volume's `scan_for_copy` does the actual list_directory work
        // and is counted via this wrapper's `list_directory` only if the inner
        // backend actually calls it. InMemory's `scan_for_copy` walks the entries
        // map directly, so calls from this path don't bump `list_dir_calls` —
        // which is exactly what we want for the cold-cache assertion (a real
        // list_directory call only happens on the oracle path when we miss).
        self.inner.scan_for_copy_batch_with_boundary(paths, boundary)
    }
}

/// Unique-per-test id so tests can run in parallel without colliding in
/// the listing cache / `VolumeManager`.
fn unique(suffix: &str) -> String {
    static N: AtomicU64 = AtomicU64::new(0);
    format!(
        "scanprev_{}_{}_{}",
        suffix,
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    )
}

fn make_file_entry(name: &str, parent: &str, size: u64) -> FileEntry {
    FileEntry {
        size: Some(size),
        permissions: 0o644,
        owner: "test".to_string(),
        group: "staff".to_string(),
        ..FileEntry::test_row(name, format!("{}/{}", parent.trim_end_matches('/'), name), false, false)
    }
}

fn make_dir_entry(name: &str, parent: &str) -> FileEntry {
    FileEntry {
        permissions: 0o755,
        owner: "test".to_string(),
        group: "staff".to_string(),
        ..FileEntry::test_row(name, format!("{}/{}", parent.trim_end_matches('/'), name), true, false)
    }
}

fn make_symlinked_dir_entry(name: &str, parent: &str) -> FileEntry {
    FileEntry {
        permissions: 0o755,
        owner: "test".to_string(),
        group: "staff".to_string(),
        ..FileEntry::test_row(name, format!("{}/{}", parent.trim_end_matches('/'), name), true, true)
    }
}

/// Inserts a CachedListing directly into the panes' listing engine. Returns the listing_id.
/// A cached pane listing owned by the caller: the guard removes it from the
/// panes' listing cache on drop, unwind included.
#[must_use = "bind the guard; dropping it immediately removes the listing"]
fn insert_listing(
    panes: &PaneListings,
    tag: &str,
    volume_id: &VolumeId,
    path: &str,
    entries: Vec<FileEntry>,
) -> TestListingGuard {
    TestListing::new()
        .volume(volume_id.as_str())
        .path(path)
        .entries(entries)
        .sequence(1)
        .insert(panes.panes(), tag)
}

/// Test 1: when the parent listing is watcher-backed, scan-preview reads sizes
/// from the cache and never calls `list_directory` on the volume.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn scan_preview_uses_authoritative_listing_for_top_level_files() {
    let panes = PaneListings::new();
    let vid = unique("uses_watched");

    // Pre-populate the InMemoryVolume so the wrapper's `list_directory` would
    // actually return useful data IF called. We assert it ISN'T called.
    let vol = Arc::new(CountingWatchedVolume::new("watched-vol", true));
    // Note: we do NOT also seed entries via `create_file`. The whole point is
    // that the oracle reads from the cached listing rather than the backend.
    panes.show_volume(&test_volume_id(&vid), vol.clone() as Arc<dyn Volume>);

    let cached = vec![
        make_file_entry("a.jpg", "/dcim", 1000),
        make_file_entry("b.jpg", "/dcim", 2000),
        make_file_entry("c.jpg", "/dcim", 3000),
    ];
    let _listing = insert_listing(&panes, "listing", &test_volume_id(&vid), "/dcim", cached);

    let sources = vec![
        cmdr_fs::app_path!("/dcim/a.jpg").to_owned(),
        cmdr_fs::app_path!("/dcim/b.jpg").to_owned(),
        cmdr_fs::app_path!("/dcim/c.jpg").to_owned(),
    ];
    let is_cancelled = || false;
    let on_progress = |_: cmdr_fs::volume::ListingProgress| {};
    let result = run_oracle_aware_batch_scan(
        panes.as_ref(),
        vol.as_ref(),
        &test_volume_id(&vid),
        &sources,
        &is_cancelled,
        None,
        &on_progress,
        None,
        cmdr_fs::os_junk_files::OsJunkFiles::Include,
    )
    .await
    .expect("oracle-aware batch scan should succeed");

    assert_eq!(
        vol.list_dir_count(),
        0,
        "expected zero list_directory calls on oracle hit"
    );
    assert_eq!(result.aggregate.file_count, 3);
    assert_eq!(result.aggregate.total_bytes, 6000);
    assert_eq!(result.per_path.len(), 3);
    // Order matches the caller's `sources` order, per BatchScanResult contract.
    assert_eq!(result.per_path[0].0.as_str(), "/dcim/a.jpg");
    assert_eq!(result.per_path[1].0.as_str(), "/dcim/b.jpg");
    assert_eq!(result.per_path[2].0.as_str(), "/dcim/c.jpg");
}

/// "Only some files" over a warm listing (#707): picked files, picked folders' children, and a pick
/// the listing doesn't know (so the volume answers for it) are all judged, counted once each.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_filter_judges_warm_and_cold_picks_alike() {
    let panes = PaneListings::new();
    let vid = unique("only_some");
    let vol = Arc::new(CountingWatchedVolume::new("only-some-vol", true));
    for unknown in ["/dcim/new.jpg", "/dcim/new.txt"] {
        let path = AppPath::from_normalized(unknown).expect("a canonical path");
        vol.inner.create_file(path, b"12345").await.unwrap();
    }
    panes.show_volume(&test_volume_id(&vid), vol.clone() as Arc<dyn Volume>);
    let listed = vec![
        make_file_entry("a.jpg", "/dcim", 1000),
        make_file_entry("b.txt", "/dcim", 2000),
        make_dir_entry("sub", "/dcim"),
    ];
    let _listing = insert_listing(&panes, "listing", &test_volume_id(&vid), "/dcim", listed);
    let below = vec![
        make_file_entry("c.JPG", "/dcim/sub", 300),
        make_file_entry("d.txt", "/dcim/sub", 400),
    ];
    let _sub_listing = insert_listing(&panes, "listing", &test_volume_id(&vid), "/dcim/sub", below);

    let sources = ["a.jpg", "b.txt", "sub", "new.jpg", "new.txt"].map(|name| {
        AppPath::from_normalized(&format!("/dcim/{name}"))
            .expect("a canonical path")
            .to_owned()
    });
    let only_pictures = cmdr_fs::name_filter::NameFilter {
        include: vec!["*.jpg".to_owned()],
        exclude: Vec::new(),
    };
    let leaves_out = ScanLeavesOut::from(LeftOutFiles::of_copy(Default::default(), &only_pictures));
    let result = run_oracle_aware_batch_scan(
        panes.as_ref(),
        vol.as_ref(),
        &test_volume_id(&vid),
        &sources,
        &|| false,
        None,
        &|_| {},
        None,
        leaves_out.clone(),
    )
    .await
    .expect("the scan answers");

    let kept: Vec<_> = result.per_path.iter().map(|(path, _)| path.as_str()).collect();
    assert_eq!(kept, ["/dcim/a.jpg", "/dcim/sub", "/dcim/new.jpg"]);
    assert_eq!(result.aggregate.file_count, 3);
    assert_eq!(result.aggregate.total_bytes, 1305);
    assert_eq!(leaves_out.left_out_by_filter(), 3);
    let selected: Vec<_> = leaves_out.selected_left_out();
    assert_eq!(selected, [sources[1].clone(), sources[4].clone()]);
}

/// Test 2: when `listing_watch_coverage` returns false (watcher dead), the oracle
/// returns None and we fall through to the volume's `scan_for_copy_batch`
/// path, which on InMemoryVolume calls scan_for_copy per path (no list_directory
/// call). What we really want to assert: the oracle did NOT short-circuit
/// (so the per-path data still comes from the volume backend, not the cache).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn scan_preview_falls_through_when_watcher_dead() {
    let panes = PaneListings::new();
    let vid = unique("dead_watcher");

    let vol = Arc::new(CountingWatchedVolume::new("dead-watcher-vol", false));
    // Seed the backend so the cold-path scan can answer correctly.
    vol.inner
        .create_file(app_path!("/cold/a.jpg"), b"hello-12byte")
        .await
        .unwrap();
    panes.show_volume(&test_volume_id(&vid), vol.clone() as Arc<dyn Volume>);

    // Cached entries with a clearly-bogus size: if the oracle were used despite
    // the watcher being dead, the result would carry this size instead of the
    // backend's real 12 bytes.
    let cached = vec![make_file_entry("a.jpg", "/cold", 99999)];
    let _listing = insert_listing(&panes, "listing", &test_volume_id(&vid), "/cold", cached);

    let sources = vec![cmdr_fs::app_path!("/cold/a.jpg").to_owned()];
    let is_cancelled = || false;
    let on_progress = |_: cmdr_fs::volume::ListingProgress| {};
    let result = run_oracle_aware_batch_scan(
        panes.as_ref(),
        vol.as_ref(),
        &test_volume_id(&vid),
        &sources,
        &is_cancelled,
        None,
        &on_progress,
        None,
        cmdr_fs::os_junk_files::OsJunkFiles::Include,
    )
    .await
    .expect("scan should succeed via fallthrough");

    assert_eq!(result.aggregate.file_count, 1);
    // Real backend size (12 bytes "hello-12byte"), NOT the cached 99999.
    assert_eq!(
        result.aggregate.total_bytes, 12,
        "watcher-dead path must NOT consume the cached size"
    );
}

/// Test 3: when a subfolder of the scanned dir is open in another pane (a
/// second watcher-backed listing in the listing cache), the walker reuses that
/// subfolder's listing and never lists it via the volume.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn scan_preview_uses_cached_subfolder_listing_when_other_pane_has_it() {
    let panes = PaneListings::new();
    let vid = unique("subfolder_pane");

    let vol = Arc::new(CountingWatchedVolume::new("subfolder-vol", true));
    panes.show_volume(&test_volume_id(&vid), vol.clone() as Arc<dyn Volume>);

    // Parent pane lists `/a` with one entry: subfolder `sub` (a directory).
    let parent_cached = vec![make_dir_entry("sub", "/a")];
    let _parent_listing = insert_listing(&panes, "listing", &test_volume_id(&vid), "/a", parent_cached);

    // Other pane lists `/a/sub` with two cached files. Both panes share the
    // same volume; `listing_watch_coverage` returns true volume-wide so the oracle
    // hits both.
    let sub_cached = vec![
        make_file_entry("x.txt", "/a/sub", 100),
        make_file_entry("y.txt", "/a/sub", 200),
    ];
    let _sub_listing = insert_listing(&panes, "listing", &test_volume_id(&vid), "/a/sub", sub_cached);

    // Scanning a copy of `/a` (selecting the subfolder).
    let sources = vec![cmdr_fs::app_path!("/a/sub").to_owned()];
    let is_cancelled = || false;
    let on_progress = |_: cmdr_fs::volume::ListingProgress| {};
    let result = run_oracle_aware_batch_scan(
        panes.as_ref(),
        vol.as_ref(),
        &test_volume_id(&vid),
        &sources,
        &is_cancelled,
        None,
        &on_progress,
        None,
        cmdr_fs::os_junk_files::OsJunkFiles::Include,
    )
    .await
    .expect("scan should succeed");

    assert_eq!(
        vol.list_dir_count(),
        0,
        "expected no list_directory call when the subfolder is open in another pane"
    );
    assert_eq!(result.aggregate.file_count, 2);
    // The selected `/a/sub` itself, as a backend's own scan counts it
    // (`CopyScanResult::dir_count`); it holds no folder.
    assert_eq!(result.aggregate.dir_count, 1);
    assert_eq!(result.per_path[0].1.dir_count, 1);
    assert_eq!(result.aggregate.total_bytes, 300);
}

/// An archive's sizes are its own claims: hard links to one hostile sparse file in a
/// tar add up past 2^64. Wrapped round, the sum would pass every space check.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sizes_that_add_up_past_what_a_number_holds_never_wrap_round_to_a_small_one() {
    const HALF: u64 = 1 << 63;
    let panes = PaneListings::new();
    let vid = unique("huge_claims");
    let vol = Arc::new(CountingWatchedVolume::new("huge-claims", true));
    panes.show_volume(&test_volume_id(&vid), vol.clone() as Arc<dyn Volume>);
    let top = vec![
        make_file_entry("one", "/a", HALF),
        make_file_entry("two", "/a", HALF),
        make_dir_entry("sub", "/a"),
    ];
    let _top = insert_listing(&panes, "listing", &test_volume_id(&vid), "/a", top);
    let sub = vec![
        make_file_entry("three", "/a/sub", HALF),
        make_file_entry("four", "/a/sub", HALF),
    ];
    let _sub = insert_listing(&panes, "listing", &test_volume_id(&vid), "/a/sub", sub);
    for sources in [vec!["/a/one", "/a/two"], vec!["/a/sub"], vec!["/a/sub", "/a/one"]] {
        let sources: Vec<_> = sources
            .into_iter()
            .map(|path| AppPath::from_normalized(path).expect("an app path").to_owned())
            .collect();
        let result = run_oracle_aware_batch_scan(
            panes.as_ref(),
            vol.as_ref(),
            &test_volume_id(&vid),
            &sources,
            &|| false,
            None,
            &|_| {},
            None,
            cmdr_fs::os_junk_files::OsJunkFiles::Include,
        )
        .await
        .expect("scan should succeed");
        assert_eq!(result.aggregate.total_bytes, u64::MAX, "{sources:?}");
        assert_eq!(result.aggregate.dedup_bytes, u64::MAX, "{sources:?}");
    }
}

/// A transfer's live tree hears every entry the oracle walk serves from cached
/// listings, top-level files and walked subfolders alike, with no volume I/O.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn scan_preview_records_what_the_oracle_serves() {
    let panes = PaneListings::new();
    use cmdr_fs::testing::scan_recording::{Recorded, ScanRecording};

    let vid = unique("oracle_records");
    let vol = Arc::new(CountingWatchedVolume::new("records-vol", true));
    panes.show_volume(&test_volume_id(&vid), vol.clone() as Arc<dyn Volume>);
    let _parent = insert_listing(
        &panes,
        "listing",
        &test_volume_id(&vid),
        "/a",
        vec![make_dir_entry("sub", "/a"), make_file_entry("top.txt", "/a", 7)],
    );
    let _sub = insert_listing(
        &panes,
        "listing",
        &test_volume_id(&vid),
        "/a/sub",
        vec![make_file_entry("x.txt", "/a/sub", 100)],
    );
    let recording = Arc::new(ScanRecording::default());

    let sources = vec![
        cmdr_fs::app_path!("/a/sub").to_owned(),
        cmdr_fs::app_path!("/a/top.txt").to_owned(),
    ];
    let is_cancelled = || false;
    let on_progress = |_: cmdr_fs::volume::ListingProgress| {};
    run_oracle_aware_batch_scan(
        panes.as_ref(),
        vol.as_ref(),
        &test_volume_id(&vid),
        &sources,
        &is_cancelled,
        None,
        &on_progress,
        Some(Arc::clone(&recording) as Arc<dyn cmdr_fs::volume::ScanRecorder>),
        cmdr_fs::os_junk_files::OsJunkFiles::Include,
    )
    .await
    .expect("scan should succeed");

    assert_eq!(vol.list_dir_count(), 0);
    assert_eq!(
        recording.sorted(),
        vec![
            Recorded::dir("/a/sub"),
            Recorded::file("/a/sub/x.txt", 100),
            Recorded::file("/a/top.txt", 7),
        ]
    );
}

/// Test 4: a cached entry with `is_symlink == true` and `is_directory == true`
/// is counted as one file-shaped entry. The walker must NOT recurse into it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn scan_preview_preserves_symlink_semantics() {
    let panes = PaneListings::new();
    let vid = unique("symlink");

    let vol = Arc::new(CountingWatchedVolume::new("symlink-vol", true));
    panes.show_volume(&test_volume_id(&vid), vol.clone() as Arc<dyn Volume>);

    // /a is open, has one entry: `link-to-elsewhere`, a symlinked directory.
    let parent_cached = vec![make_symlinked_dir_entry("link-to-elsewhere", "/a")];
    let _parent_listing = insert_listing(&panes, "listing", &test_volume_id(&vid), "/a", parent_cached);

    // We do NOT cache anything for /a/link-to-elsewhere. If the walker were
    // to recurse into a symlinked directory, the oracle would miss for that
    // child and `list_directory` would be called. We assert that doesn't happen.

    let sources = vec![cmdr_fs::app_path!("/a/link-to-elsewhere").to_owned()];
    let is_cancelled = || false;
    let on_progress = |_: cmdr_fs::volume::ListingProgress| {};
    let result = run_oracle_aware_batch_scan(
        panes.as_ref(),
        vol.as_ref(),
        &test_volume_id(&vid),
        &sources,
        &is_cancelled,
        None,
        &on_progress,
        None,
        cmdr_fs::os_junk_files::OsJunkFiles::Include,
    )
    .await
    .expect("symlink scan should succeed");

    assert_eq!(
        vol.list_dir_count(),
        0,
        "expected no list_directory call: symlinks must not be recursed into"
    );
    // Symlink counts as one file-shaped entry (size 0 from the default
    // FileEntry; the walker just records what the cache holds).
    assert_eq!(result.aggregate.file_count, 1);
    assert_eq!(result.aggregate.dir_count, 0);
}

/// Test 5: if the user closes pane B (where `/a/sub` was open) right before
/// the walker recurses into `/a/sub`, the oracle returns None for `/a/sub`
/// and the walker falls through to `volume.list_directory`. The end-to-end
/// result is still correct.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn scan_preview_handles_listing_closed_mid_walk() {
    let panes = PaneListings::new();
    let vid = unique("mid_walk_close");

    let vol = Arc::new(CountingWatchedVolume::new("mid-walk-vol", true));
    // Seed the backing volume with what /a/sub really contains, so the
    // fallthrough path produces sensible results.
    vol.inner
        .create_file(app_path!("/a/sub/real.bin"), b"abcdef")
        .await
        .unwrap();
    panes.show_volume(&test_volume_id(&vid), vol.clone() as Arc<dyn Volume>);

    // Parent pane lists `/a` with one entry: subfolder `sub`.
    let parent_cached = vec![make_dir_entry("sub", "/a")];
    let _parent_listing = insert_listing(&panes, "listing", &test_volume_id(&vid), "/a", parent_cached);

    // Pane B has `/a/sub` cached too, but we close it BEFORE running the scan.
    let sub_entries = vec![make_file_entry("phantom.bin", "/a/sub", 12345)];
    let sub_listing = insert_listing(&panes, "listing", &test_volume_id(&vid), "/a/sub", sub_entries);
    // Simulate pane B closing: remove the listing right before the scan.
    drop(sub_listing);

    let sources = vec![cmdr_fs::app_path!("/a/sub").to_owned()];
    let is_cancelled = || false;
    let on_progress = |_: cmdr_fs::volume::ListingProgress| {};
    let result = run_oracle_aware_batch_scan(
        panes.as_ref(),
        vol.as_ref(),
        &test_volume_id(&vid),
        &sources,
        &is_cancelled,
        None,
        &on_progress,
        None,
        cmdr_fs::os_junk_files::OsJunkFiles::Include,
    )
    .await
    .expect("mid-walk close scan should succeed");

    // /a is still oracle-hit (it's the parent of the input source). The
    // recursion into /a/sub goes through `scan_subtree_with_oracle` which
    // misses the closed sub-listing and calls `volume.list_directory`.
    assert!(
        vol.list_dir_count() >= 1,
        "expected fallthrough to list_directory for the closed /a/sub listing"
    );
    // Result should reflect the real backend content, not the stale cached
    // phantom file.
    assert_eq!(result.aggregate.file_count, 1);
    assert_eq!(
        result.aggregate.total_bytes, 6,
        "should reflect real file size, not the stale cache"
    );
}

/// Answers every scan as one empty file, whatever the path: a batch scan that
/// echoes each source it was handed.
struct ScansAnyPath {
    inner: InMemoryVolume,
}

impl Volume for ScansAnyPath {
    cmdr_fs::plain_volume_answers!(plain =>
        delete_directory, resolved_path, backend_kind, links_land_last, listings_end_early, node_identity,
        reached_node, supports_local_fs_access, tells_links_apart, undecided_folder, unlisted_files,
        create_directory_errors_on_existing_dir, flush_writes, unknown_length_files,
    );
    fn name(&self) -> &str {
        "scans-any-path"
    }
    fn root(&self) -> &AppPath {
        self.inner.root()
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn list_directory<'a>(
        &'a self,
        _path: &'a AppPath,
        _on_progress: Option<&'a (dyn Fn(cmdr_fs::volume::ListingProgress) + Sync)>,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<FileEntry>, VolumeError>> + Send + 'a>> {
        Box::pin(async { Ok(Vec::new()) })
    }
    fn get_metadata<'a>(
        &'a self,
        _path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<FileEntry, VolumeError>> + Send + 'a>> {
        Box::pin(async { Err(VolumeError::NotSupported) })
    }
    fn exists<'a>(&'a self, _path: &'a AppPath) -> Pin<Box<dyn Future<Output = bool> + Send + 'a>> {
        Box::pin(async { true })
    }
    fn is_directory<'a>(
        &'a self,
        _path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<bool, VolumeError>> + Send + 'a>> {
        Box::pin(async { Ok(false) })
    }
    fn scan_for_copy<'a>(
        &'a self,
        _path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<CopyScanResult, VolumeError>> + Send + 'a>> {
        Box::pin(async {
            Ok(CopyScanResult {
                file_count: 1,
                dir_count: 0,
                total_bytes: 0,
                dedup_bytes: 0,
                top_level_is_directory: false,
                top_level_modified_at: None,
                top_level_created_at: None,
            })
        })
    }
}

/// The merged result keys each source by its app path, where a scheme root is
/// ONE name: `sftp:` and `sftp://` (no authority, so no real volume's path)
/// are two sources with a result each, as the aggregate already counts them.
/// Keyed by `std::path`, which reads both as the one component `sftp:`, the
/// second overwrote the first and the batch listed one result for two.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn scan_preview_keeps_a_result_per_source_that_differs_only_in_a_bare_scheme_root() {
    let panes = PaneListings::new();
    let vid = unique("bare_scheme");
    let vol = ScansAnyPath {
        inner: InMemoryVolume::new("scans-any-path"),
    };
    let sources: Vec<AppPathBuf> = ["sftp:", "sftp://"]
        .iter()
        .map(|text| {
            AppPath::from_listed_row(text)
                .expect("a row the door keeps as spelled")
                .into_owned()
        })
        .collect();
    let is_cancelled = || false;
    let on_progress = |_: cmdr_fs::volume::ListingProgress| {};
    let result = run_oracle_aware_batch_scan(
        panes.as_ref(),
        &vol,
        &test_volume_id(&vid),
        &sources,
        &is_cancelled,
        None,
        &on_progress,
        None,
        cmdr_fs::os_junk_files::OsJunkFiles::Include,
    )
    .await
    .expect("scan");

    assert_eq!(result.aggregate.file_count, 2);
    let keys: Vec<&str> = result.per_path.iter().map(|(path, _)| path.as_str()).collect();
    assert_eq!(keys, ["sftp:", "sftp://"]);
}

/// A POSIX volume's `sub\a.jpg` is one name in `/dcim` on every host, so the pane's
/// listing of `/dcim` answers for it. On Windows `Path` read it as `a.jpg` in
/// `/dcim/sub`, and a pane showing `/dcim/sub` answered with that other file's size;
/// the delete's outage re-check (`entry_in_parent_listing`) read the same wrong entry.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn scan_preview_reads_a_backslash_name_from_its_own_folder() {
    let panes = PaneListings::new();
    let vid = unique("backslash");
    let vol = Arc::new(CountingWatchedVolume::new("watched-vol", true));
    panes.show_volume(&test_volume_id(&vid), vol.clone() as Arc<dyn Volume>);
    let mut names = ["sub\\a.jpg", "foo\\..", "..\\bar", "a:b", "trail.", "trail ", "C:\\x"];
    let _own = insert_listing(
        &panes,
        "own",
        &test_volume_id(&vid),
        "/dcim",
        names.iter().map(|name| make_file_entry(name, "/dcim", 1000)).collect(),
    );
    // The decoy `Path`'s Windows split pointed at.
    let _decoy = insert_listing(
        &panes,
        "decoy",
        &test_volume_id(&vid),
        "/dcim/sub",
        vec![make_file_entry("a.jpg", "/dcim/sub", 9999)],
    );

    names.sort_unstable();
    let sources: Vec<AppPathBuf> = names
        .iter()
        .map(|name| {
            AppPath::from_listed_row(&format!("/dcim/{name}"))
                .expect("a row the door keeps as spelled")
                .into_owned()
        })
        .collect();
    let result = run_oracle_aware_batch_scan(
        panes.as_ref(),
        vol.as_ref(),
        &test_volume_id(&vid),
        &sources,
        &|| false,
        None,
        &|_: cmdr_fs::volume::ListingProgress| {},
        None,
        cmdr_fs::os_junk_files::OsJunkFiles::Include,
    )
    .await
    .expect("oracle-aware batch scan should succeed");

    assert_eq!(vol.list_dir_count(), 0, "answered from the panes' listings");
    assert_eq!(result.aggregate.file_count, 7);
    assert_eq!(result.aggregate.total_bytes, 7000, "no decoy's 9,999 bytes");

    let entry = super::scan_preview::entry_in_parent_listing(
        panes.as_ref(),
        vol.as_ref(),
        &test_volume_id(&vid),
        &crate::testing::app_path_buf("/dcim/sub\\a.jpg"),
    )
    .expect("the listed entry");
    assert_eq!(entry.size, Some(1000), "the entry in /dcim, not the decoy");
}
