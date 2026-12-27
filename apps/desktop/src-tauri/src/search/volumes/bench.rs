//! What a folder search pays to be up to date: [`catch_up_volume`] on a big made-up
//! index, alone and while the background refresh rebuilds the same arena.
//! `#[ignore]`d: it prints numbers, doesn't assert.
//!
//! ```bash
//! # Builds `index-<rows>.db` in the folder the first time, and reuses it after.
//! CMDR_SEARCH_BENCH_DIR=/tmp/x CMDR_SEARCH_BENCH_ENTRIES=5000000 cargo nextest run --release \
//!   -p cmdr --lib --run-ignored only bench_catching_up_for_folder_searches --no-capture
//! ```
//!
//! Findings: `docs/notes/search-fresh-files-2026-12-25.md`.

use cmdr_fs::testing::test_volume_id;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use cmdr_index::store::{IndexStore, ROOT_ID};
use rusqlite::Connection;

use super::*;
use crate::pluralize::pluralize;
use crate::search::context::SearchContext;
use crate::search::index_source::{IndexSource, PathNamespace, scope_pairs};
use crate::search::ranking::ImportanceWeights;
use crate::search::seam::search_covered;
use crate::search::types::{PatternType, SearchQuery};

/// Rows a made-up folder holds, itself included.
const FOLDER_ROWS: usize = 20;
/// How long each stretch of searches runs: two refresh intervals and a bit.
const STRETCH: Duration = Duration::from_secs(65);
/// How fast the indexer commits on an idle boot disk ([`get_loaded`]).
const COMMIT_EVERY: Duration = Duration::from_millis(175);

fn insert(conn: &Connection, parent: i64, name: &str, is_dir: bool) -> i64 {
    IndexStore::insert_entry_v2(
        conn,
        parent,
        name,
        is_dir,
        false,
        Some(4096),
        Some(4096),
        Some(1_700_000_000),
        None,
    )
    .expect("insert a row")
}

/// `rows` rows as folders of [`FOLDER_ROWS`], a hundred folders to a folder above.
fn build(db: &Path, rows: usize) {
    let _store = IndexStore::open(db).expect("open store");
    let conn = IndexStore::open_write_connection(db).expect("write connection");
    IndexStore::update_meta(&conn, "volume_path", "/Volumes/bench").expect("meta");
    conn.execute_batch("BEGIN").expect("begin");
    let mut above = ROOT_ID;
    for folder in 0..rows / FOLDER_ROWS {
        if folder.is_multiple_of(100) {
            above = insert(&conn, ROOT_ID, &format!("group-{folder:08}"), true);
        }
        let parent = insert(&conn, above, &format!("folder-{folder:08}"), true);
        for file in 1..FOLDER_ROWS {
            insert(&conn, parent, &format!("file-{folder:08}-{file:02}.txt"), false);
        }
    }
    conn.execute_batch("COMMIT; PRAGMA wal_checkpoint(TRUNCATE);")
        .expect("commit");
}

/// Commit `rows` new files into the first folder, as the watcher does.
fn write_rows(conn: &Connection, rows: usize) {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let stamp = std::process::id();
    conn.execute_batch("BEGIN").expect("begin");
    for _ in 0..rows {
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        insert(conn, ROOT_ID, &format!("new-{stamp}-{n:08}.txt"), false);
    }
    conn.execute_batch("COMMIT").expect("commit");
}

fn loaded(load: VolumeLoad) -> Arc<LoadedVolume> {
    match load {
        VolumeLoad::Loaded(volume) => volume,
        VolumeLoad::NotIndexed => panic!("the bench volume has an index"),
        VolumeLoad::Failed(e) => panic!("the bench volume loads: {e}"),
    }
}

/// One search in a folder, holding the arena for as long as a real one does.
fn search_folder(volume: &LoadedVolume) {
    let query = SearchQuery {
        name_pattern: Some("file-0000".to_string()),
        pattern_type: PatternType::Glob,
        min_size: None,
        max_size: None,
        modified_after: None,
        modified_before: None,
        is_directory: None,
        include_paths: Some(vec!["/Volumes/bench".to_string()]),
        exclude_dir_names: None,
        include_path_ids: None,
        tags: Vec::new(),
        count_only: false,
        skip_index: false,
        limit: 30,
        case_sensitive: None,
        exclude_system_dirs: Some(false),
        sort_by: None,
    };
    let empty = ImportanceWeights::empty();
    let source = IndexSource(volume);
    let scope = scope_pairs(&["/Volumes/bench".to_string()], None, PathNamespace::Os);
    search_covered(&source, &source, &query, &scope, &SearchContext::for_test(&empty)).expect("the search succeeds");
}

/// When the searches of a stretch start.
enum Pace {
    /// So many at once, each time that long has passed.
    Every(Duration, usize),
    /// So many searchers, each asking again as soon as it's answered.
    Nonstop(usize),
}

/// How many arenas searches are reading at once: each arena's address, with its searches.
/// ❌ Not by a `Weak`, which stops a catch-up from growing the arena in place.
#[derive(Default)]
struct Held {
    searches: Mutex<HashMap<usize, usize>>,
    most: AtomicUsize,
}

impl Held {
    /// Run `search` on `arena`, counting it as held meanwhile.
    fn during(&self, arena: &SearchIndex, search: impl FnOnce()) {
        let address = arena.rows_address();
        let mut searches = self.searches.lock_ignore_poison();
        *searches.entry(address).or_default() += 1;
        self.most.fetch_max(searches.len(), Ordering::Relaxed);
        drop(searches);
        search();
        let mut searches = self.searches.lock_ignore_poison();
        if let Some(count) = searches.get_mut(&address) {
            *count -= 1;
        }
        searches.retain(|_, count| *count > 0);
    }
}

/// What [`get_loaded`] does for a stale boot disk, which the bench volume isn't.
fn refresh_when_due(volume_id: &VolumeId) {
    if claim_load_slot(volume_id, REFRESH_MIN_INTERVAL) {
        let volume_id = volume_id.clone();
        std::thread::spawn(move || refresh_volume(&volume_id));
    }
}

#[allow(
    clippy::print_stderr,
    reason = "an ignored measurement harness prints its table to stderr for `--nocapture`; it never runs in the app or CI"
)]
fn report(label: &str, mut waits: Vec<Duration>) {
    waits.sort_unstable();
    let at = |percent: usize| waits[(waits.len() - 1) * percent / 100];
    let slow = waits.iter().filter(|wait| **wait > Duration::from_secs(1)).count();
    eprintln!(
        "  {label}: {} searches, median {:.2?}, p90 {:.2?}, p99 {:.2?}, max {:.2?}, {slow} over 1 s",
        waits.len(),
        at(50),
        at(90),
        at(99),
        at(100)
    );
}

#[test]
#[ignore = "benchmark; needs CMDR_SEARCH_BENCH_DIR, and a few GB of memory"]
#[allow(
    clippy::print_stderr,
    reason = "an ignored measurement harness prints its table to stderr for `--nocapture`; it never runs in the app or CI"
)]
fn bench_catching_up_for_folder_searches() {
    // allowed-native-text: a native path out of the environment.
    let Some(dir) = std::env::var_os("CMDR_SEARCH_BENCH_DIR").map(PathBuf::from) else {
        eprintln!("CMDR_SEARCH_BENCH_DIR not set; skipping");
        return;
    };
    let rows: usize = std::env::var("CMDR_SEARCH_BENCH_ENTRIES")
        .ok()
        .and_then(|n| n.parse().ok())
        .unwrap_or(5_000_000);
    let _search_data = install_data_dir_for_test(&dir);
    let volume_id = rows.to_string();
    let volume_id = volume_id.as_str();
    let db = dir.join(format!("index-{volume_id}.db"));
    if !db.exists() {
        let started = Instant::now();
        build(&db, rows);
        eprintln!("built {} in {:.1?}", db.display(), started.elapsed());
    }

    eprintln!("\n{}", db.display());
    for run in 1..=3 {
        forget_volume(&test_volume_id(volume_id));
        let started = Instant::now();
        let volume = loaded(ensure_volume(&test_volume_id(volume_id)));
        eprintln!("  load {run}: {} rows in {:.2?}", volume.index.len(), started.elapsed());
    }

    let writer = IndexStore::open_write_connection(&db).expect("write connection");
    for new_rows in [0, 1, 1_000, 10_000] {
        for shared in [false, true] {
            write_rows(&writer, new_rows);
            let warm = loaded(ensure_volume(&test_volume_id(volume_id)));
            let was_at = warm.index.rows_address();
            // Another search still reading the arena.
            let reader = shared.then(|| Arc::clone(&warm));
            drop(warm);
            let started = Instant::now();
            let caught_up = loaded(catch_up_volume(&test_volume_id(volume_id), started));
            let took = started.elapsed();
            let how = if caught_up.index.rows_address() == was_at {
                "in place"
            } else {
                "copied"
            };
            eprintln!(
                "  catch-up of {}, another reader: {shared}: {took:.2?}, {how}",
                pluralize(new_rows as u64, "row")
            );
            drop(reader);
        }
    }

    // Searchers over a disk the indexer keeps writing to. The dialog searches by itself a
    // second after the last key; the last two are worse than anything it does.
    // `CMDR_SEARCH_BENCH_ONLY` picks one by the start of its name, for measuring its memory alone.
    let only = std::env::var("CMDR_SEARCH_BENCH_ONLY").unwrap_or_default();
    for (label, pace) in [
        (
            "a person: a search every 1.1 s",
            Pace::Every(Duration::from_millis(1_100), 1),
        ),
        (
            "an agent: five searches at once every 3 s",
            Pace::Every(Duration::from_secs(3), 5),
        ),
        (
            "stress: a search every 150 ms",
            Pace::Every(Duration::from_millis(150), 1),
        ),
        ("a crowd: 20 searchers that never pause", Pace::Nonstop(20)),
    ]
    .into_iter()
    .filter(|(label, ..)| label.starts_with(&only))
    {
        forget_volume(&test_volume_id(volume_id));
        drop(loaded(ensure_volume(&test_volume_id(volume_id))));
        LAST_LOAD_STARTED.lock_ignore_poison().remove(volume_id);
        let stop = AtomicBool::new(false);
        let waits = Mutex::new(Vec::new());
        let copies = AtomicUsize::new(0);
        let held = Held::default();
        std::thread::scope(|scope| {
            scope.spawn(|| {
                let writer = IndexStore::open_write_connection(&db).expect("write connection");
                while !stop.load(Ordering::Relaxed) {
                    write_rows(&writer, 5);
                    std::thread::sleep(COMMIT_EVERY);
                }
            });
            let one_search = || {
                let started = Instant::now();
                let warm = loaded(ensure_volume(&test_volume_id(volume_id)));
                refresh_when_due(&test_volume_id(volume_id));
                let (was_at, was_rows) = (warm.index.rows_address(), warm.index.len());
                drop(warm);
                let volume = loaded(catch_up_volume(&test_volume_id(volume_id), started));
                waits.lock_ignore_poison().push(started.elapsed());
                if volume.index.rows_address() != was_at && volume.index.len() > was_rows {
                    copies.fetch_add(1, Ordering::Relaxed);
                }
                held.during(&volume.index, || search_folder(&volume));
            };
            let began = Instant::now();
            match pace {
                Pace::Every(every, at_once) => {
                    while began.elapsed() < STRETCH {
                        for _ in 0..at_once {
                            scope.spawn(one_search);
                        }
                        std::thread::sleep(every);
                    }
                }
                Pace::Nonstop(searchers) => std::thread::scope(|crowd| {
                    for _ in 0..searchers {
                        crowd.spawn(|| {
                            while began.elapsed() < STRETCH {
                                one_search();
                            }
                        });
                    }
                }),
            }
            stop.store(true, Ordering::Relaxed);
        });
        report(label, waits.into_inner().expect("no searcher panicked"));
        eprintln!(
            "    {} answered from another arena than the one they found (a copy, or a refresh that landed), at most {} \
             arenas in searches' hands at once",
            copies.load(Ordering::Relaxed),
            held.most.load(Ordering::Relaxed)
        );
    }
    forget_volume(&test_volume_id(volume_id));
}
