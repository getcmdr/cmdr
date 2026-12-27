//! What's kept of the folders searches read, and that an answer from it is the one a fresh look at the
//! drive would give.
//!
//! Over a real `Index` and an in-memory drive, through the two doors a search has: a live run (Enter, an
//! agent) and `run_blocking` (typing, paging, "Show all").

use std::collections::BTreeMap;
use std::sync::atomic::AtomicBool;

use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::entry::FileEntry;
use cmdr_fs::testing::test_volume_id;
use cmdr_fs::volume::{BackendKind, InMemoryVolume, ListingProgress, VolumeError};
use cmdr_index::testing::host::{FakeVolumeProvider, test_lock};
use cmdr_index::{CoverageDimension, Index, NoopEventSink};

use super::*;
use crate::search::execute::testing::{Ran, run_live, run_live_as, run_live_into};
use crate::search::execute::{run_blocking, run_live_collected};
use crate::search::live::{self, RunOrigin, WalkEnding};
use crate::search::types::{PatternType, SearchQuery, SearchResult};
use crate::search::volumes;
use cmdr_search::run::AnswerEnding;

/// A mount root where a path routes to a volume of its own.
#[cfg(target_os = "macos")]
const ROOT: &str = "/Volumes/search-ground-test";
#[cfg(not(target_os = "macos"))]
const ROOT: &str = "/media/search-ground-test";
const VOLUME_ID: &str = "search-ground-test";
/// Under nextest's cap for one test.
const PATIENCE: Duration = Duration::from_secs(7);

// ── The drive ────────────────────────────────────────────────────────

type Fut<'a, T> = std::pin::Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// A drive that counts its listings, and holds one back when a test says so.
struct Drive {
    inner: InMemoryVolume,
    listed: Mutex<Vec<String>>,
    /// The folder whose listing waits, and whether one is waiting.
    held: Mutex<Option<String>>,
    waiting: AtomicBool,
    let_go: tokio::sync::Notify,
    /// The folders that won't be listed.
    refused: Mutex<Vec<String>>,
    /// A server, as far as the index can tell, which it won't read.
    is_server: bool,
}

impl Drive {
    /// `files` by path below the root, with their sizes. Folders are the ones they're in.
    fn holding(files: &BTreeMap<String, u64>) -> Arc<Self> {
        let mut entries: BTreeMap<String, FileEntry> = BTreeMap::new();
        for (file, size) in files {
            let path = format!("{ROOT}/{file}");
            let folders = path.match_indices('/').map(|(at, _)| &path[..at]);
            for folder in folders.filter(|folder| folder.len() > ROOT.len()) {
                let name = folder.rsplit('/').next().unwrap_or_default();
                entries.insert(folder.to_string(), FileEntry::test_row(name, folder, true, false));
            }
            let name = file.rsplit('/').next().unwrap_or_default();
            entries.insert(
                path.clone(),
                FileEntry {
                    size: Some(*size),
                    modified_at: Some(1_700_000_000 + size),
                    ..FileEntry::test_row(name, path, false, false)
                },
            );
        }
        Arc::new(Self {
            inner: InMemoryVolume::with_entries("Ground", entries.into_values().collect()).with_root(ROOT),
            listed: Mutex::default(),
            held: Mutex::default(),
            waiting: AtomicBool::new(false),
            let_go: tokio::sync::Notify::new(),
            refused: Mutex::default(),
            is_server: false,
        })
    }

    /// Say no to these folders from now on, and to no other.
    fn refuse(&self, folders: &[&str]) {
        *self.refused.lock_ignore_poison() = folders.iter().map(|folder| at(folder)).collect();
    }

    fn hold(&self, folder: &str) {
        self.waiting.store(false, Ordering::SeqCst);
        *self.held.lock_ignore_poison() = Some(at(folder));
    }

    fn wait_until_held(&self) {
        cmdr_fs::testing::wait_until(PATIENCE, "a listing to be held", || self.waiting.load(Ordering::SeqCst));
    }

    fn let_go(&self) {
        *self.held.lock_ignore_poison() = None;
        self.let_go.notify_one();
    }

    /// The folders listed since the last time this was asked, below the root.
    fn listed(&self) -> Vec<String> {
        let mut listed = std::mem::take(&mut *self.listed.lock_ignore_poison());
        listed.sort_unstable();
        listed
            .iter()
            .map(|path| {
                path.strip_prefix(ROOT)
                    .unwrap_or(path)
                    .trim_start_matches('/')
                    .to_string()
            })
            .collect()
    }
}

impl Volume for Drive {
    cmdr_fs::plain_volume_answers!(plain =>
        delete_directory, resolved_path, links_land_last, listings_end_early, node_identity, reached_node,
        supports_local_fs_access, tells_links_apart, undecided_folder, unlisted_files,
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
    fn backend_kind(&self) -> BackendKind {
        if self.is_server {
            BackendKind::Sftp
        } else {
            self.inner.backend_kind()
        }
    }
    fn list_directory<'a>(
        &'a self,
        path: &'a AppPath,
        on_progress: Option<&'a (dyn Fn(ListingProgress) + Sync)>,
    ) -> Fut<'a, Result<Vec<FileEntry>, VolumeError>> {
        Box::pin(async move {
            let wire = path.wire().into_owned();
            self.listed.lock_ignore_poison().push(wire.clone());
            if self.held.lock_ignore_poison().as_ref() == Some(&wire) {
                self.waiting.store(true, Ordering::SeqCst);
                self.let_go.notified().await;
            }
            if self.refused.lock_ignore_poison().contains(&wire) {
                return Err(VolumeError::NotFound(wire));
            }
            self.inner.list_directory(path, on_progress).await
        })
    }
    fn get_metadata<'a>(&'a self, path: &'a AppPath) -> Fut<'a, Result<FileEntry, VolumeError>> {
        self.inner.get_metadata(path)
    }
    fn exists<'a>(&'a self, path: &'a AppPath) -> Fut<'a, bool> {
        self.inner.exists(path)
    }
    fn is_directory<'a>(&'a self, path: &'a AppPath) -> Fut<'a, Result<bool, VolumeError>> {
        self.inner.is_directory(path)
    }
}

/// A drive nothing has indexed, and everything a test asks of it. Field order is teardown order: the seams
/// go back before the locks do.
struct Bench {
    _installed: Box<dyn std::any::Any>,
    _search_data: Box<dyn std::any::Any>,
    data: tempfile::TempDir,
    index: Index,
    volumes: Arc<FakeVolumeProvider>,
    drive: Arc<Drive>,
    _one_run_at_a_time: std::sync::MutexGuard<'static, ()>,
    _serialized: std::sync::MutexGuard<'static, ()>,
}

impl Drop for Bench {
    fn drop(&mut self) {
        volumes::forget_volume_for_test(&test_volume_id(VOLUME_ID));
        let _ = self.index.forget_volume(&test_volume_id(VOLUME_ID));
        manager().unregister(VOLUME_ID);
        BOUND_FOR_TEST.store(0, Ordering::Relaxed);
    }
}

impl Bench {
    fn with(files: &BTreeMap<String, u64>) -> Self {
        let serialized = test_lock();
        let one_run_at_a_time = live::test_registry_lock();
        volumes::forget_volume_for_test(&test_volume_id(VOLUME_ID));
        let data = tempfile::tempdir().expect("index data dir");
        let search_data = volumes::install_data_dir_for_test(data.path());
        let drive = Drive::holding(files);
        let provider = FakeVolumeProvider::shared();
        provider
            .register(&test_volume_id(VOLUME_ID), Arc::clone(&drive) as Arc<dyn Volume>)
            .mark_network(ROOT);
        let (index, installed) = Index::builder()
            .data_dir(data.path())
            .volumes(Arc::clone(&provider) as Arc<_>)
            .events(NoopEventSink::shared())
            .install_for_test();
        plug_in(&drive);
        Self {
            _installed: Box::new(installed),
            _search_data: Box::new(search_data),
            data,
            index,
            volumes: provider,
            drive,
            _one_run_at_a_time: one_run_at_a_time,
            _serialized: serialized,
        }
    }

    /// Put other files on the drive, behind everybody's back.
    fn now_holds(&mut self, files: &BTreeMap<String, u64>) {
        self.drive = Drive::holding(files);
        self.volumes
            .register(&test_volume_id(VOLUME_ID), Arc::clone(&self.drive) as Arc<dyn Volume>);
        manager().unregister(VOLUME_ID);
        plug_in(&self.drive);
    }

    /// List `folder` into the index, as indexing the drive would.
    fn index_folder(&self, folder: &str) {
        let walk = self
            .index
            .cover(
                &test_volume_id(VOLUME_ID),
                vec![at(folder)],
                CoverageDimension::Listing,
                CancellationToken::new(),
            )
            .expect("the drive is walkable");
        while walk.next_batch().is_some() {}
        assert!(!walk.finish().cancelled);
        self.drive.listed();
    }

    fn has_an_index(&self) -> bool {
        self.data.path().join(format!("index-{VOLUME_ID}.db")).exists()
    }
}

fn manager() -> &'static crate::volume_registry::VolumeManager {
    crate::volume_registry::get_volume_manager()
}

/// Show the app the drive, which is where a search learns its mount root.
fn plug_in(drive: &Arc<Drive>) {
    let id = VolumeId::from_wire(VOLUME_ID);
    manager().register(&id, Arc::clone(drive) as Arc<dyn Volume>);
}

/// `folder` below the root, as an absolute path. The root itself for `""`.
fn at(folder: &str) -> String {
    format!("{ROOT}/{folder}").trim_end_matches('/').to_string()
}

fn drive_of(files: &[(&str, u64)]) -> BTreeMap<String, u64> {
    files.iter().map(|(path, size)| (path.to_string(), *size)).collect()
}

fn query(folder: &str, pattern: &str) -> SearchQuery {
    SearchQuery {
        name_pattern: Some(pattern.to_string()),
        pattern_type: PatternType::Glob,
        min_size: None,
        max_size: None,
        modified_after: None,
        modified_before: None,
        is_directory: None,
        include_paths: Some(vec![at(folder)]),
        exclude_dir_names: None,
        include_path_ids: None,
        tags: Vec::new(),
        count_only: false,
        skip_index: false,
        limit: 10_000,
        case_sensitive: Some(false),
        exclude_system_dirs: Some(false),
        sort_by: None,
    }
}

/// What Enter answers.
fn enter(folder: &str, pattern: &str) -> Ran {
    run_live(query(folder, pattern), &test_volume_id(VOLUME_ID))
}

/// What typing answers.
fn typed(query: SearchQuery) -> SearchResult {
    run_blocking(query).expect("the search runs")
}

fn found(answer: &SearchResult) -> Vec<String> {
    let mut paths: Vec<String> = answer
        .entries
        .iter()
        .map(|entry| {
            entry
                .path
                .strip_prefix(ROOT)
                .unwrap_or(&entry.path)
                .trim_start_matches('/')
                .to_string()
        })
        .collect();
    paths.sort_unstable();
    paths
}

fn below_root(paths: &[String]) -> Vec<String> {
    let mut below: Vec<String> = paths
        .iter()
        .map(|path| {
            path.strip_prefix(ROOT)
                .unwrap_or(path)
                .trim_start_matches('/')
                .to_string()
        })
        .collect();
    below.sort_unstable();
    below
}

// ── Typing, paging, and "Show all" ───────────────────────────────────

#[test]
fn typing_and_show_all_answer_from_folders_a_search_read() {
    let files: BTreeMap<String, u64> = (0..10_050)
        .map(|i| (format!("photos/{}/img-{i}.jpg", i % 7), i))
        .collect();
    let bench = Bench::with(&files);
    let before = typed(query("photos", "img"));
    assert_eq!(before.uncovered_scopes, [at("photos")], "nobody has read it");

    let mut first_page = query("photos", "img");
    first_page.limit = 30;
    let ran = run_live(first_page.clone(), &test_volume_id(VOLUME_ID));
    assert_eq!((ran.paths.len(), ran.match_count), (30, 10_050));
    bench.drive.listed();

    // The next page, the whole pane, the next letters, and other words altogether.
    first_page.limit = 60;
    assert_eq!(typed(first_page).entries.len(), 60);
    let all = typed(query("photos", "img"));
    assert_eq!(
        (all.entries.len(), all.total_count),
        (10_000, 10_050),
        "up to what a pane holds"
    );
    assert_eq!(typed(query("photos", "img-1004")).total_count, 11);
    assert_eq!(typed(query("photos", "9.jpg")).total_count, 1_005);
    assert_eq!(
        found(&typed(query("photos/3", "img-10"))).len() as u32,
        typed(query("photos/3", "img-10")).total_count
    );
    assert!(all.uncovered_scopes.is_empty() && all.unresolved_scopes.is_empty());

    assert!(bench.drive.listed().is_empty(), "with no folder read again");
    assert!(!bench.has_an_index(), "and nothing written down");
    // Ground nobody read stays a gap, and is never passed off as empty.
    assert_eq!(typed(query("music", "img")).uncovered_scopes, [at("music")]);
}

#[test]
fn a_rows_place_and_size_are_the_ones_an_index_would_give() {
    // The dialog shows these rows as it shows an indexed drive's: ranked, and folders with what they hold.
    let bench = Bench::with(&drive_of(&[
        ("w/report/big.bin", 5_000),
        ("w/report/deep/more.bin", 700),
        ("w/old report.txt", 30),
        ("w/report.txt", 20),
        ("w/reports/x", 1),
    ]));
    enter("w", "report");
    let mut by_name = query("w", "report");
    by_name.is_directory = Some(true);
    let folders = typed(by_name.clone());
    let sizes: BTreeMap<&str, Option<u64>> = folders
        .entries
        .iter()
        .map(|entry| (entry.name.as_str(), entry.size))
        .collect();
    assert_eq!(sizes, BTreeMap::from([("report", Some(5_700)), ("reports", Some(1))]));
    by_name.min_size = Some(1_000);
    assert_eq!(found(&typed(by_name)), ["w/report"], "and a size filter reads them");

    let from_memory = typed(query("w", "report"));
    bench.index_folder("w");
    let from_the_index = typed(query("w", "report"));
    let rows = |answer: &SearchResult| {
        let rows = answer.entries.iter();
        rows.map(|entry| {
            (
                entry.path.clone(),
                entry.size,
                entry.modified_at,
                entry.parent_path.clone(),
                entry.icon_id.clone(),
            )
        })
        .collect::<Vec<_>>()
    };
    assert_eq!(rows(&from_memory), rows(&from_the_index), "row for row, in order");
    assert!(
        from_memory.entries.iter().all(|entry| entry.entry_id == 0),
        "with no id to look up"
    );
}

#[test]
fn a_search_of_the_folder_above_shows_what_was_read_below_it_at_once() {
    let bench = Bench::with(&drive_of(&[("s/a/one.txt", 1), ("s/b/two.txt", 2), ("three.txt", 3)]));
    enter("s/a", "txt");
    // Typing takes what there is.
    assert_eq!(found(&typed(query("", "txt"))), ["s/a/one.txt"]);

    // Enter does too, before it has read a single folder, and doesn't report it again.
    bench.drive.hold("");
    let sink = Arc::new(live::events::CollectorSearchEventSink::default());
    let watched = Arc::clone(&sink);
    let searching = std::thread::spawn(move || {
        run_live_into(
            "above",
            RunOrigin::Agent,
            query("", "txt"),
            &test_volume_id(VOLUME_ID),
            &watched,
        )
    });
    bench.drive.wait_until_held();
    cmdr_fs::testing::wait_until(PATIENCE, "the first rows", || sink.rows().len() == 1);
    bench.drive.let_go();
    let ran = searching.join().expect("it ends");
    assert_eq!(below_root(&ran.paths), ["s/a/one.txt", "s/b/two.txt", "three.txt"]);
    assert_eq!((ran.walk, ran.match_count), (WalkEnding::Completed, 3));
}

// ── Stopping, and carrying on ────────────────────────────────────────

#[test]
fn a_search_carries_on_from_where_a_stopped_one_got_to() {
    let bench = Bench::with(&drive_of(&[
        ("s/a/one.txt", 1),
        ("s/b/two.txt", 2),
        ("s/b/deep/three.txt", 3),
        ("s/c/four.txt", 4),
    ]));
    // Escape, with one folder's listing still out. The rest of that level has arrived.
    bench.drive.hold("s/b");
    let searching = std::thread::spawn(|| {
        run_live_as(
            "stopped",
            RunOrigin::Dialog { order: 1 },
            query("s", "txt"),
            &test_volume_id(VOLUME_ID),
        )
    });
    bench.drive.wait_until_held();
    cmdr_fs::testing::wait_until(PATIENCE, "the other folders to arrive", || {
        typed(query("s", "txt")).total_count == 2
    });
    live::cancel_live_run("stopped");
    assert_eq!(searching.join().expect("it ends").walk, WalkEnding::Cancelled);
    // It stops without that listing. Let go of earlier, the listing could still make it in.
    cmdr_fs::testing::wait_until(PATIENCE, "the read to stop", || {
        grounds_of(&test_volume_id(VOLUME_ID))
            .iter()
            .all(|ground| ground.is_over())
    });
    bench.drive.let_go();
    bench.drive.listed();

    let again = enter("s", "txt");
    assert_eq!(
        below_root(&again.paths),
        ["s/a/one.txt", "s/b/deep/three.txt", "s/b/two.txt", "s/c/four.txt"]
    );
    assert_eq!((again.walk, again.match_count), (WalkEnding::Completed, 4));
    assert_eq!(bench.drive.listed(), ["s/b", "s/b/deep"], "only what was missing");

    // Two reads now have it between them, and answer as one.
    let folders = {
        let mut folders = query("s", "*");
        folders.is_directory = Some(true);
        folders.min_size = Some(5);
        typed(folders)
    };
    assert_eq!(found(&folders), ["s", "s/b"], "sizes add up across the two");
    assert_eq!(enter("s", "t").walk, WalkEnding::NothingToWalk);
    assert_eq!(
        typed(query("s", "b")).total_count,
        1,
        "a folder both know is one folder"
    );
}

/// A count has no rows to tell twins by, so every overlap shows in it.
#[test]
fn a_count_that_reads_counts_nothing_twice() {
    let counted = |folder: &str, pattern: &str| {
        let mut counting = query(folder, pattern);
        counting.count_only = true;
        run_live(counting, &test_volume_id(VOLUME_ID)).match_count
    };
    let bench = Bench::with(&drive_of(&[
        ("s/a/one.txt", 1),
        ("s/b/two.txt", 2),
        ("s/b/deep/three.txt", 3),
    ]));
    enter("s/a", "txt");
    assert_eq!(counted("s", "txt"), 3, "`a` is in memory, and in the way of the read");

    volumes::drop_all_indices();
    bench.drive.hold("s/b");
    let searching = std::thread::spawn(|| {
        run_live_as(
            "stopped",
            RunOrigin::Dialog { order: 1 },
            query("s", "txt"),
            &test_volume_id(VOLUME_ID),
        )
    });
    bench.drive.wait_until_held();
    live::cancel_live_run("stopped");
    assert_eq!(searching.join().expect("it ends").walk, WalkEnding::Cancelled);
    cmdr_fs::testing::wait_until(PATIENCE, "the read to stop", || {
        grounds_of(&test_volume_id(VOLUME_ID))
            .iter()
            .all(|ground| ground.is_over())
    });
    bench.drive.let_go();
    assert_eq!(
        counted("s", "b"),
        1,
        "the stopped read named `b`, and the next one lists it"
    );
    assert_eq!(counted("s", "b"), 1, "and from memory");
}

/// The index can hold what's below a folder it never listed, and a stopped read some of the same.
#[test]
fn what_the_index_and_half_a_read_both_have_counts_once() {
    let bench = Bench::with(&drive_of(&[("s/a/in/one.txt", 1), ("s/b/two.txt", 2)]));
    bench.index_folder("s/a/in");
    let everything = ["s", "s/a", "s/a/in", "s/a/in/one.txt", "s/b", "s/b/two.txt"];
    bench.drive.hold("s/b");
    let searching = std::thread::spawn(|| {
        run_live_as(
            "stopped",
            RunOrigin::Dialog { order: 1 },
            query("s", "*"),
            &test_volume_id(VOLUME_ID),
        )
    });
    bench.drive.wait_until_held();
    cmdr_fs::testing::wait_until(PATIENCE, "what's in `a` to arrive", || {
        typed(query("s", "*")).total_count == 5
    });
    assert_eq!(found(&typed(query("s", "*"))), everything[..5], "all but what's in `b`");
    live::cancel_live_run("stopped");
    assert_eq!(searching.join().expect("it ends").walk, WalkEnding::Cancelled);
    bench.drive.let_go();

    let mut counting = query("s", "*");
    counting.count_only = true;
    assert_eq!(run_live(counting, &test_volume_id(VOLUME_ID)).match_count, 6);
    assert_eq!(found(&typed(query("s", "*"))), everything);
}

/// A stopped read names a folder it didn't list, and a search of that folder alone can be reading it, about
/// to report the folder itself.
#[test]
fn a_folder_one_read_named_and_another_is_about_to_is_answered_for() {
    let bench = Bench::with(&drive_of(&[("s/a/one.txt", 1), ("s/b/two.txt", 2)]));
    bench.drive.hold("s/b");
    let searching = std::thread::spawn(|| {
        run_live_as(
            "stopped",
            RunOrigin::Dialog { order: 1 },
            query("s", "*"),
            &test_volume_id(VOLUME_ID),
        )
    });
    bench.drive.wait_until_held();
    cmdr_fs::testing::wait_until(PATIENCE, "the rest to arrive", || {
        typed(query("s", "one")).total_count == 1
    });
    live::cancel_live_run("stopped");
    assert_eq!(searching.join().expect("it ends").walk, WalkEnding::Cancelled);
    cmdr_fs::testing::wait_until(PATIENCE, "the read to stop", || {
        grounds_of(&test_volume_id(VOLUME_ID))
            .iter()
            .all(|ground| ground.is_over())
    });

    let plan = with_reads(&test_volume_id(VOLUME_ID), Some(ROOT.to_string()), &[at("s")], |_| {
        false
    });
    let followed: Vec<&String> = plan.followed.iter().flat_map(|followed| &followed.roots).collect();
    assert_eq!(followed, [&at("s/b")]);
    let weights = crate::search::ranking::ImportanceWeights::empty();
    let ctx = crate::search::context::SearchContext {
        rules: crate::search::NameRules::host(),
        home_dir: None,
        weights: &weights,
    };
    let answer = answer(&query("s", "*"), &[], None, &plan, &ctx).expect("the search runs");
    assert!(answer.answered.contains(&cmdr_fs::path_hash::hash_path(&at("s/b"))));
    bench.drive.let_go();
}

#[test]
fn a_read_stops_when_the_last_search_on_it_does_and_not_before() {
    let bench = Bench::with(&drive_of(&[("s/a/one.txt", 1), ("s/b/two.txt", 2)]));
    bench.drive.hold("s/b");
    let run = |id: &'static str| {
        std::thread::spawn(move || run_live_as(id, RunOrigin::Agent, query("s", "txt"), &test_volume_id(VOLUME_ID)))
    };
    let first = run("first");
    bench.drive.wait_until_held();
    let second = run("second");
    let read = || grounds_of(&test_volume_id(VOLUME_ID)).pop().expect("one read");
    cmdr_fs::testing::wait_until(PATIENCE, "both to be on it", || {
        read().state.lock_ignore_poison().followers.len() == 2
    });

    live::cancel_live_run("first");
    assert_eq!(first.join().expect("it ends").walk, WalkEnding::Cancelled);
    assert!(!read().cancel.is_cancelled(), "somebody still waits for it");
    bench.drive.let_go();
    let second = second.join().expect("it ends");
    assert_eq!((second.walk, second.match_count), (WalkEnding::Completed, 2));
}

/// Handing an agent its answer is not a cancel. The read goes on, and what it finds is there for the next
/// call, which is what makes "run it again" honest advice.
#[test]
fn an_agent_that_stops_waiting_does_not_stop_the_read() {
    let bench = Bench::with(&drive_of(&[("s/a/one.txt", 1), ("s/b/two.txt", 2)]));
    // Held, so no machine is fast or slow enough for the read to be over by then.
    bench.drive.hold("s/b");
    let agent = |budget| {
        run_live_collected(query("s", "txt"), Some(&test_volume_id(VOLUME_ID)), budget).expect("the search starts")
    };
    let cut_short = agent(Duration::from_millis(1));
    assert!(
        matches!(cut_short.ending, AnswerEnding::StillWalking),
        "the answer says so: {:?}",
        cut_short.ending
    );
    bench.drive.wait_until_held();
    bench.drive.let_go();
    cmdr_fs::testing::wait_until(PATIENCE, "the read to get to the end by itself", || {
        grounds_of(&test_volume_id(VOLUME_ID))
            .iter()
            .all(|ground| ground.is_over())
    });

    bench.drive.listed();
    let next = agent(PATIENCE);
    let AnswerEnding::Settled(coverage) = &next.ending else {
        panic!("it has everything at once: {:?}", next.ending);
    };
    assert_eq!((coverage.walk, next.match_count), (WalkEnding::NothingToWalk, 2));
    assert!(bench.drive.listed().is_empty(), "nothing is read twice");
}

// ── Beside an index ──────────────────────────────────────────────────

#[test]
fn the_index_takes_over_a_folder_once_it_has_listed_it() {
    let bench = Bench::with(&drive_of(&[("s/a/one.txt", 1), ("s/b/two.txt", 2)]));
    bench.index_folder("s/a");
    // An arena is loaded, and knows of `a` alone.
    assert_eq!(enter("s", "txt").match_count, 2);
    bench.index_folder("s/b");
    bench.index_folder("s");
    // The index covers all of it now, from rows the arena has never seen.
    let after = typed(query("s", "txt"));
    assert_eq!(found(&after), ["s/a/one.txt", "s/b/two.txt"]);
    let mut counting = query("s", "txt");
    counting.count_only = true;
    assert_eq!(typed(counting).total_count, 2, "counted once, by one of them");
}

#[test]
fn what_the_index_remembers_of_a_folder_gives_way_to_what_was_read_there() {
    let mut bench = Bench::with(&drive_of(&[
        ("s/a/one.txt", 1),
        ("s/a/gone.txt", 2),
        ("s/b/two.txt", 3),
    ]));
    // The index has rows in `s` and has never listed `s` itself, so all of it counts as uncovered.
    bench.index_folder("s/a");
    bench.now_holds(&drive_of(&[
        ("s/a/one.txt", 1),
        ("s/a/new.txt", 50),
        ("s/b/two.txt", 3),
    ]));

    // While the folder is being read, both answer, and a file both have is one file.
    let mut counting = query("s", "txt");
    counting.count_only = true;
    let ran = run_live(counting.clone(), &test_volume_id(VOLUME_ID));
    assert_eq!(ran.match_count, 4, "`gone` is the index's word until the read is over");
    // Then what was read is the truth.
    let after = typed(query("s", "txt"));
    assert_eq!(found(&after), ["s/a/new.txt", "s/a/one.txt", "s/b/two.txt"]);
    assert_eq!(typed(counting).total_count, 3);

    // Folder sizes are the drive's too, the ones above what was read included.
    let mut folders = query("", "s");
    folders.is_directory = Some(true);
    let folders = typed(folders);
    let sizes: Vec<_> = folders
        .entries
        .iter()
        .map(|entry| (entry.name.as_str(), entry.size))
        .collect();
    assert_eq!(sizes, [("s", Some(54))]);
}

// ── How long it's kept ───────────────────────────────────────────────

#[test]
fn a_read_too_big_to_keep_is_answered_whole_and_read_again() {
    let files: BTreeMap<String, u64> = (0..500).map(|i| (format!("s/{}/f-{i}", i % 50), i)).collect();
    let bench = Bench::with(&files);
    BOUND_FOR_TEST.store(100, Ordering::Relaxed);
    for _ in 0..2 {
        let ran = enter("s", "f-");
        assert_eq!((ran.paths.len(), ran.match_count), (500, 500));
        assert_eq!(bench.drive.listed().len(), 51, "every folder, each time");
        assert!(!has_any(&test_volume_id(VOLUME_ID)));
    }
}

#[test]
fn room_is_made_by_dropping_the_oldest_read() {
    let files: BTreeMap<String, u64> = (0..90).map(|i| (format!("{}/f-{i}", i % 3), i)).collect();
    let bench = Bench::with(&files);
    BOUND_FOR_TEST.store(75, Ordering::Relaxed);
    for folder in ["0", "1", "2"] {
        assert_eq!(enter(folder, "f-").match_count, 30);
    }
    bench.drive.listed();
    assert_eq!(typed(query("0", "f-")).uncovered_scopes, [at("0")]);
    assert_eq!(typed(query("1", "f-")).total_count, 30);
    assert_eq!(typed(query("2", "f-")).total_count, 30);
}

#[test]
fn it_goes_with_the_arenas_once_nobody_is_reading() {
    // The dialog has been closed for half a minute, and "Open in pane" left a search filling a pane.
    let bench = Bench::with(&drive_of(&[("s/a/one.txt", 1), ("s/b/two.txt", 2), ("t/x.txt", 3)]));
    enter("t", "txt");
    bench.drive.hold("s/b");
    let pane = std::thread::spawn(|| enter("s", "txt"));
    bench.drive.wait_until_held();
    volumes::drop_all_indices();
    let kept = || {
        grounds_of(&test_volume_id(VOLUME_ID))
            .iter()
            .map(|ground| ground.roots.all().to_vec())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        kept(),
        [[at("s")]],
        "the finished read went, and the one going on didn't"
    );
    bench.drive.let_go();
    let pane = pane.join().expect("it ends");
    assert_eq!((pane.walk, pane.match_count), (WalkEnding::Completed, 2));
    volumes::drop_all_indices();
    assert!(kept().is_empty(), "and goes with the next drop");
}

#[test]
fn an_index_that_is_forgotten_takes_even_a_running_read_out_of_the_store() {
    let bench = Bench::with(&drive_of(&[("s/a/one.txt", 1), ("s/b/two.txt", 2)]));
    bench.drive.hold("s/b");
    let searching = std::thread::spawn(|| enter("s", "txt"));
    bench.drive.wait_until_held();
    volumes::forget_volume_for_test(&test_volume_id(VOLUME_ID));
    assert!(!has_any(&test_volume_id(VOLUME_ID)));
    bench.drive.let_go();
    assert_eq!(
        searching.join().expect("it ends").match_count,
        2,
        "with the answer under way still whole"
    );
    assert!(!has_any(&test_volume_id(VOLUME_ID)));
}

#[test]
fn a_drive_that_left_takes_what_was_read_of_it_along() {
    let mut bench = Bench::with(&drive_of(&[("s/one.txt", 1)]));
    enter("s", "txt");
    assert_eq!(typed(query("s", "txt")).total_count, 1);

    manager().unregister(VOLUME_ID);
    assert!(
        !has_any(&test_volume_id(VOLUME_ID)),
        "a drive that isn't there has nothing to show"
    );
    plug_in(&bench.drive);
    enter("s", "txt");
    // Pulled, and plugged in again with who knows what on it.
    bench.now_holds(&drive_of(&[("s/two.txt", 2)]));
    assert!(!has_any(&test_volume_id(VOLUME_ID)), "nor has it from its life before");
    assert_eq!(below_root(&enter("s", "txt").paths), ["s/two.txt"]);
}

// ── Which folders are inside which ───────────────────────────────────

/// The folders above are in the arena to spell paths with, and a search for all of a read scans past them.
#[test]
fn the_folders_above_a_read_are_never_found() {
    let _bench = Bench::with(&drive_of(&[("s/b/deep/three.txt", 3), ("s/b/two.txt", 2)]));
    enter("s/b/deep", "*");
    assert_eq!(
        found(&typed(query("s/b/deep", "*"))),
        ["s/b/deep", "s/b/deep/three.txt"]
    );
    let mut counting = query("s/b/deep", "*");
    counting.count_only = true;
    assert_eq!(typed(counting).total_count, 2);
    // Part of what a read holds is still only that part.
    enter("s", "*");
    assert_eq!(
        found(&typed(query("s/b/deep", "*"))),
        ["s/b/deep", "s/b/deep/three.txt"]
    );
}

#[test]
fn a_folder_inside_another_is_read_with_it() {
    let outer = |roots: &[&str]| outermost(&roots.iter().map(|root| root.to_string()).collect::<Vec<_>>());
    assert_eq!(outer(&["/a/b", "/a", "/ab", "/a/b/c", "/c/d"]), ["/a", "/ab", "/c/d"]);
    assert_eq!(outer(&["/a", "/"]), ["/"]);
    assert_eq!(outer(&["C:/", "C:/Users", "D:/x"]), ["C:/", "D:/x"]);
    assert_eq!(outer(&["/a", "/a"]), ["/a"]);
    assert!(is_under("/a", "/a") && is_under("/a/b", "/a") && is_under("/a", "/") && is_under("C:/a", "C:/"));
    assert!(!is_under("/ab", "/a") && !is_under("/", "/a"));

    // Many asked at once say the same.
    let all = ["/", "/a", "/a!", "/a/b", "/a/b/c", "/ab", "/c", "C:/", "C:/a", "C:/a/b"];
    for folder in all {
        let one = Folders::of(&[folder.to_string()]);
        for path in all {
            assert_eq!(one.hold(path), is_under(path, folder), "{path} in {folder}");
        }
        let inside: Vec<&str> = all
            .into_iter()
            .filter(|path| *path != folder && is_under(path, folder))
            .collect();
        let every = Folders::of(&all.map(str::to_string));
        assert_eq!(every.inside(folder).collect::<Vec<_>>(), inside, "in {folder}");
    }
}

mod boot_disk;
mod gaps;
mod scan_bench;
mod skip_index;

// ── Any order of searches and indexing ───────────────────────────────

mod proptests {
    use super::*;
    use proptest::prelude::*;

    #[derive(Debug, Clone)]
    enum Step {
        /// Enter in a folder.
        Enter(String),
        /// The same, for the number alone.
        Count(String),
        /// Enter, stopped while a folder's listing is out.
        Stopped { scope: String, at: String },
        /// Enter, with a folder that won't be listed.
        Refused { scope: String, at: String },
        /// The index lists a folder.
        Index(String),
        /// Everything read is let go of.
        Forget,
    }

    fn folder() -> impl Strategy<Value = String> {
        prop::collection::vec("[ab]", 0..4).prop_map(|names| names.join("/"))
    }

    fn step() -> impl Strategy<Value = Step> {
        prop_oneof![
            3 => folder().prop_map(Step::Enter),
            1 => folder().prop_map(Step::Count),
            2 => (folder(), folder()).prop_map(|(scope, below)| Step::Stopped {
                at: [scope.as_str(), below.as_str()].join("/").trim_matches('/').to_string(),
                scope,
            }),
            1 => (folder(), folder()).prop_map(|(scope, below)| Step::Refused {
                at: [scope.as_str(), below.as_str()].join("/").trim_matches('/').to_string(),
                scope,
            }),
            2 => folder().prop_map(Step::Index),
            1 => Just(Step::Forget),
        ]
    }

    /// Every entry of the drive in `scope`, folders and the scope itself included, whose name has an `a`.
    fn expected(files: &BTreeMap<String, u64>, scope: &str) -> Vec<String> {
        let mut all = std::collections::BTreeSet::new();
        for file in files.keys() {
            all.extend(file.match_indices('/').map(|(at, _)| file[..at].to_string()));
            all.insert(file.clone());
        }
        all.into_iter()
            .filter(|path| scope.is_empty() || is_under(path, scope))
            .filter(|path| path.rsplit('/').next().is_some_and(|name| name.contains('a')))
            .collect()
    }

    fn says_its_short(coverage: &cmdr_search::run::SearchRunCoverage) -> bool {
        coverage.abandoned_ground || !coverage.failed_roots.is_empty()
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(24))]

        /// Whatever was searched, stopped, refused, and indexed before, a search finds each entry there is
        /// once, typing finds the same, and a folder holds what it holds. While a folder that wouldn't be
        /// listed is still remembered as such, a search that's short says so.
        #[test]
        fn a_search_answers_as_a_fresh_look_would(
            names in prop::collection::btree_set("[ab](/[ab]){0,3}/f[ab]", 1..12),
            steps in prop::collection::vec(step(), 1..6),
        ) {
            let files: BTreeMap<String, u64> = names.into_iter().zip(1..).collect();
            let has = |folder: &str| folder.is_empty() || files.keys().any(|file| file.starts_with(&format!("{folder}/")));
            let bench = Bench::with(&files);
            let mut was_refused = false;
            for step in &steps {
                match step {
                    Step::Refused { scope, at: refused } if has(scope) && has(refused) => {
                        bench.drive.refuse(&[refused.as_str()]);
                        was_refused = true;
                        let (paths, coverage) = gaps::enter_and_hear(&[scope.as_str()], "a");
                        bench.drive.refuse(&[]);
                        let expected = expected(&files, scope);
                        prop_assert!(paths.iter().all(|path| expected.contains(path)), "{:?} of {:?}", step, steps);
                        prop_assert!(paths == expected || says_its_short(&coverage), "{:?} of {:?}", step, steps);
                    }
                    Step::Enter(scope) if has(scope) && was_refused => {
                        let (paths, coverage) = gaps::enter_and_hear(&[scope.as_str()], "a");
                        let expected = expected(&files, scope);
                        prop_assert!(paths.iter().all(|path| expected.contains(path)), "{:?} of {:?}", step, steps);
                        prop_assert!(paths == expected || says_its_short(&coverage), "{:?} of {:?}", step, steps);
                    }
                    Step::Enter(scope) if has(scope) => {
                        let ran = enter(scope, "a");
                        let expected = expected(&files, scope);
                        prop_assert_eq!(&below_root(&ran.paths), &expected, "{:?} of {:?}", step, steps);
                        prop_assert_eq!(ran.match_count as usize, expected.len(), "{:?} of {:?}", step, steps);

                        let typed_too = typed(query(scope, "a"));
                        prop_assert_eq!(&found(&typed_too), &expected, "typed after {:?} of {:?}", step, steps);
                        prop_assert_eq!(typed_too.total_count as usize, expected.len());
                        prop_assert!(typed_too.unresolved_scopes.is_empty() && typed_too.uncovered_scopes.is_empty());
                        for entry in typed_too.entries.iter().filter(|entry| entry.is_directory) {
                            let holds: u64 = files.iter().filter(|(file, _)| is_under(&at(file), &entry.path)).map(|(_, size)| size).sum();
                            prop_assert_eq!(entry.size, Some(holds), "{} after {:?} of {:?}", entry.path, step, steps);
                        }
                    }
                    Step::Count(scope) if has(scope) && !was_refused => {
                        let mut counting = query(scope, "a");
                        counting.count_only = true;
                        let counted = run_live(counting, &test_volume_id(VOLUME_ID)).match_count as usize;
                        prop_assert_eq!(counted, expected(&files, scope).len(), "{:?} of {:?}", step, steps);
                    }
                    Step::Stopped { scope, at: held } if has(scope) && has(held) => {
                        bench.drive.hold(held);
                        let searching = {
                            let query = query(scope, "a");
                            std::thread::spawn(move || run_live_as("stopped", RunOrigin::Dialog { order: 1 }, query, &test_volume_id(VOLUME_ID)))
                        };
                        // It reaches the folder, or has no need to.
                        cmdr_fs::testing::wait_until(PATIENCE, "the search to get somewhere", || {
                            searching.is_finished() || bench.drive.waiting.load(Ordering::SeqCst)
                        });
                        live::cancel_live_run("stopped");
                        prop_assert!(searching.join().is_ok());
                        bench.drive.let_go();
                        // A permit nobody waited for must not let the next one through.
                        let _ = futures_util::FutureExt::now_or_never(bench.drive.let_go.notified());
                    }
                    Step::Index(folder) if has(folder) => bench.index_folder(folder),
                    Step::Forget => {
                        volumes::drop_all_indices();
                        was_refused = false;
                    }
                    _ => {}
                }
            }
        }
    }
}

// ── Finder tags ──────────────────────────────────────────────────────

/// Read off the drive, by the search that reads the folder, by the next one that has it from memory,
/// and by typing.
#[cfg(target_os = "macos")]
#[test]
fn tags_answer_the_same_from_a_read_and_from_memory() {
    let bench = Bench::with(&drive_of(&[
        ("tags/a.txt", 1),
        ("tags/b.txt", 2),
        ("tags/deep/c.pdf", 3),
    ]));
    for file in ["tags/a.txt", "tags/deep/c.pdf"] {
        crate::search::disk_tags::testing::tag(&at(file), "Late");
    }
    let asking = |pattern: Option<&str>| SearchQuery {
        name_pattern: pattern.map(str::to_string),
        tags: vec!["late".to_string()],
        ..query("tags", "")
    };
    let expected = [at("tags/a.txt"), at("tags/deep/c.pdf")];
    let sorted = |mut paths: Vec<String>| {
        paths.sort();
        paths
    };

    assert_eq!(
        sorted(run_live(asking(None), &test_volume_id(VOLUME_ID)).paths),
        expected
    );
    assert!(!bench.drive.listed().is_empty(), "the first search read the folder");
    assert_eq!(
        sorted(run_live(asking(None), &test_volume_id(VOLUME_ID)).paths),
        expected
    );
    let from_memory = typed(asking(Some("*.pdf")));
    assert_eq!(bench.drive.listed(), [""; 0], "and nobody did again");
    assert_eq!(from_memory.entries.len(), 1);
    assert_eq!(from_memory.entries[0].path, at("tags/deep/c.pdf"));
    assert_eq!(from_memory.entries[0].tags[0].name, "Late");
    assert_eq!(from_memory.total_count, 1);
}
