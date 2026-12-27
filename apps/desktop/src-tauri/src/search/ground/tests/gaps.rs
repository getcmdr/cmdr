//! What memory is missing, and that an answer from it never passes for a whole one.

use super::*;
use crate::search::execute::run_blocking_on;
use crate::search::execute::testing::run_live_into;
use crate::search::live::events::CollectorSearchEventSink;
use cmdr_fs::testing::test_volume_id;
use cmdr_index::store::{EntryRow, IndexStore, ROOT_ID};
use cmdr_search::run::SearchRunCoverage;

/// Enter, and everything the note above the results is made of.
pub(super) fn enter_and_hear(folders: &[&str], pattern: &str) -> (Vec<String>, SearchRunCoverage) {
    let mut query = query("", pattern);
    query.include_paths = Some(folders.iter().map(|folder| at(folder)).collect());
    hear(query)
}

/// The same for a query as it stands.
pub(super) fn hear(query: SearchQuery) -> (Vec<String>, SearchRunCoverage) {
    let sink = CollectorSearchEventSink::default();
    let ran = run_live_into(
        "heard",
        RunOrigin::Dialog { order: 1 },
        query,
        &test_volume_id(VOLUME_ID),
        &sink,
    );
    let coverage = sink.complete.lock_ignore_poison()[0].coverage.clone();
    assert_eq!(ran.paths.len(), ran.match_count as usize, "it counts what it shows");
    (below_root(&ran.paths), coverage)
}

// ── Folders that wouldn't be listed ──────────────────────────────────

/// A share says no to the folder once, and has it the next time.
#[test]
fn a_folder_that_wouldnt_open_is_never_remembered_as_empty() {
    let bench = Bench::with(&drive_of(&[("s/one.txt", 1)]));
    bench.drive.refuse(&["s"]);
    for _ in 0..2 {
        let (paths, coverage) = enter_and_hear(&["s"], "txt");
        assert!(paths.is_empty());
        assert_eq!(coverage.failed_roots, [at("s")], "each search says so");
        assert_eq!(typed(query("s", "txt")).uncovered_scopes, [at("s")]);
    }
    bench.drive.refuse(&[]);
    let (paths, coverage) = enter_and_hear(&["s"], "txt");
    assert_eq!((paths, coverage.failed_roots), (vec!["s/one.txt".to_string()], vec![]));
}

/// The last folder of a read, so nothing the share answered afterwards says whose trouble it was.
#[test]
fn a_folder_a_read_gave_up_on_is_asked_for_again() {
    let bench = Bench::with(&drive_of(&[("s/a/one.txt", 1), ("s/a/deep/two.txt", 2)]));
    bench.drive.refuse(&["s/a/deep"]);
    for _ in 0..2 {
        let (paths, coverage) = enter_and_hear(&["s"], "txt");
        assert_eq!(paths, ["s/a/one.txt"]);
        assert!(
            coverage.abandoned_ground || !coverage.failed_roots.is_empty(),
            "each search says so"
        );
    }
    bench.drive.refuse(&[]);
    let (paths, coverage) = enter_and_hear(&["s"], "txt");
    assert_eq!(paths, ["s/a/deep/two.txt", "s/a/one.txt"]);
    assert!(!coverage.abandoned_ground && coverage.failed_roots.is_empty());
}

// ── Typing where only some of it was read ────────────────────────────

#[test]
fn typing_above_what_was_read_says_the_rest_is_missing() {
    let bench = Bench::with(&drive_of(&[("s/a/one.txt", 1), ("s/b/two.txt", 2)]));
    enter("s/a", "txt");
    let above = typed(query("s", "txt"));
    assert_eq!(found(&above), ["s/a/one.txt"]);
    assert_eq!(above.uncovered_scopes, [at("s")], "nobody has read `b`");

    // The same beside an index that has never heard of the folder.
    bench.index_folder("t");
    let above = typed(query("s", "txt"));
    assert_eq!(found(&above), ["s/a/one.txt"]);
    assert_eq!(above.unresolved_scopes, [at("s")]);
    enter("s", "txt");
    let all = typed(query("s", "txt"));
    assert_eq!(found(&all), ["s/a/one.txt", "s/b/two.txt"]);
    assert!(all.unresolved_scopes.is_empty() && all.uncovered_scopes.is_empty());
}

/// A scope that names a folder and one in it is one read, which speaks for both.
#[test]
fn a_folder_read_with_the_one_its_in_isnt_reported_as_missing() {
    let bench = Bench::with(&drive_of(&[("s/a/one.txt", 1), ("t/x.txt", 2)]));
    bench.index_folder("t");
    for search in ["first", "from memory"] {
        let (paths, coverage) = enter_and_hear(&["s", "s/a"], "txt");
        assert_eq!(paths, ["s/a/one.txt"]);
        assert!(coverage.unresolved_scopes.is_empty(), "{search}: {coverage:?}");
    }
}

// ── The index moving on behind an arena ──────────────────────────────

/// The arena has to learn of a folder the index lists after a search showed it, whatever was searched in
/// between.
#[test]
fn a_search_elsewhere_doesnt_cost_the_next_one_its_rows() {
    let bench = Bench::with(&drive_of(&[("s/one.txt", 1), ("t/two.txt", 2)]));
    bench.index_folder("t");
    assert_eq!(enter("s", "txt").match_count, 1);
    assert_eq!(enter("t", "txt").match_count, 1, "all of it from the index");
    bench.index_folder("s");
    assert_eq!(found(&typed(query("s", "txt"))), ["s/one.txt"], "typed");
    assert_eq!(enter("s", "txt").match_count, 1, "and on Enter");
}

/// And a search of one part of what was shown doesn't settle it for the rest.
#[test]
fn a_search_of_a_part_doesnt_cost_the_whole_its_rows() {
    let bench = Bench::with(&drive_of(&[
        ("s/a/one.txt", 1),
        ("s/b/two.txt", 2),
        ("s/b/c/three.txt", 3),
        ("t/x.txt", 4),
    ]));
    bench.index_folder("t");
    assert_eq!(enter("s", "txt").match_count, 3);
    bench.index_folder("s/a");
    assert_eq!(found(&typed(query("s/a", "txt"))), ["s/a/one.txt"]);
    bench.index_folder("s/b");
    assert_eq!(enter("s/b/c", "txt").match_count, 1);
    bench.index_folder("s");
    assert_eq!(found(&typed(query("s/b", "txt"))), ["s/b/c/three.txt", "s/b/two.txt"]);
    assert_eq!(
        found(&typed(query("s", "txt"))),
        ["s/a/one.txt", "s/b/c/three.txt", "s/b/two.txt"]
    );
}

/// An arena read while the index had listed one folder knows nothing of the rest, and no search has shown
/// the rest either: the one before it was limited to that folder. The drive's own root is no folder to
/// catch up for, so what the arena lacks has to be known from when it was read.
#[test]
fn a_drive_indexed_after_a_search_in_a_folder_is_searched_whole() {
    let whole = ["a", "a/a", "a/a/fa", "a/b/fa"];
    let indexed_since = || {
        let bench = Bench::with(&drive_of(&[("a/a/fa", 1), ("a/b/fa", 2)]));
        bench.index_folder("a/b");
        assert_eq!(below_root(&enter("a/b", "a").paths), ["a/b/fa"]);
        bench.index_folder("");
        bench
    };
    {
        let _bench = indexed_since();
        assert_eq!(below_root(&enter("", "a").paths), whole, "on Enter");
    }
    let _bench = indexed_since();
    assert_eq!(found(&typed(query("", "a"))), whole, "typed");
}

/// Save files into the drive's index under `ids`, as one of a scan's parallel walkers does. Each file is
/// named after its id.
fn save_files(bench: &Bench, ids: std::ops::Range<i64>) {
    let db = bench.data.path().join(format!("index-{VOLUME_ID}.db"));
    let conn = IndexStore::open_write_connection(&db).expect("write connection");
    let rows: Vec<EntryRow> = ids
        .map(|id| EntryRow {
            id,
            parent_id: ROOT_ID,
            name: format!("late-{id}"),
            is_directory: false,
            is_symlink: false,
            logical_size: Some(1),
            physical_size: Some(1),
            modified_at: None,
            inode: None,
            tags: Vec::new(),
        })
        .collect();
    IndexStore::insert_entries_v2_batch(&conn, &rows).expect("save the files");
}

/// A scan's walkers take their ids before their rows are saved, so a file can land below one a search has
/// read already. While the scan runs a search goes on with what it has, and the first one after it finds
/// every file (#2571).
#[test]
fn a_file_saved_below_the_newest_one_is_found_right_after_the_scan() {
    let bench = Bench::with(&drive_of(&[("t/x.txt", 1)]));
    bench.index_folder("");
    let count = || typed(query("", "late-*")).total_count;
    assert_eq!(count(), 0);

    let scan = volumes::scan_running_for_test(&test_volume_id(VOLUME_ID));
    save_files(&bench, 1_010..1_020);
    // A folder the arena may lack is what makes a typed search of the whole drive catch up.
    volumes::mark_shown_beyond(&test_volume_id(VOLUME_ID), &[at("t")]);
    assert_eq!(count(), 10);
    save_files(&bench, 1_000..1_010);
    let arenas = volumes::arenas_built_for_test();
    volumes::mark_shown_beyond(&test_volume_id(VOLUME_ID), &[at("t")]);
    count();
    assert_eq!(
        volumes::arenas_built_for_test(),
        arenas,
        "nothing is read whole during the scan"
    );
    drop(scan);

    assert_eq!(count(), 20, "typed");
    assert_eq!(enter("", "late-*").match_count, 20, "on Enter");
    assert_eq!(volumes::arenas_built_for_test(), arenas + 1, "read whole once");

    // Outside a scan, new rows are topped up as ever.
    save_files(&bench, 1_020..1_030);
    volumes::mark_shown_beyond(&test_volume_id(VOLUME_ID), &[at("t")]);
    assert_eq!(typed(query("t", "late-*")).total_count, 0);
    assert_eq!(count(), 30);
    assert_eq!(volumes::arenas_built_for_test(), arenas + 1);
}

/// Rows land out of order outside a scan too: a new folder's walk beside live changes, all through a
/// build. On a big drive a whole read takes seconds, so typing pays for one now and then, ❌ never
/// for one a key.
#[test]
fn rows_that_keep_landing_out_of_order_dont_read_the_drive_whole_each_time() {
    let bench = Bench::with(&drive_of(&[("t/x.txt", 1)]));
    bench.index_folder("");
    save_files(&bench, 1_090..1_100);
    let count = || typed(query("", "late-*")).total_count;
    assert_eq!(count(), 10);
    save_files(&bench, 1_000..1_010);
    assert_eq!(count(), 20, "the first time, at once");

    volumes::whole_read_took_for_test(&test_volume_id(VOLUME_ID), Duration::from_secs(60));
    let arenas = volumes::arenas_built_for_test();
    for low in [1_010, 1_020, 1_030] {
        save_files(&bench, low..low + 10);
        count();
    }
    assert_eq!(volumes::arenas_built_for_test(), arenas, "it rests");

    volumes::whole_read_took_for_test(&test_volume_id(VOLUME_ID), Duration::ZERO);
    assert_eq!(count(), 50, "and then finds them all");
    assert_eq!(volumes::arenas_built_for_test(), arenas + 1);
}

/// The same on Enter, where the first search after the scan is a live one.
#[test]
fn enter_finds_a_file_saved_below_the_newest_one() {
    let bench = Bench::with(&drive_of(&[("t/x.txt", 1)]));
    bench.index_folder("");
    save_files(&bench, 1_010..1_020);
    assert_eq!(enter("", "late-*").match_count, 10);
    save_files(&bench, 1_000..1_010);
    assert_eq!(enter("", "late-*").match_count, 20);
}

/// An agent's look at one index ([`run_blocking_on`]) starts from the same arena, and it names what it
/// didn't search, so a folder it lacks would pass for one without a copy.
#[test]
fn a_look_at_one_index_finds_what_was_listed_since() {
    let mut everywhere = query("", "fa");
    everywhere.include_paths = None;
    for query in [everywhere, query("", "fa"), query("a", "fa")] {
        let bench = Bench::with(&drive_of(&[("a/fa", 1), ("b/fa", 2)]));
        bench.index_folder("b");
        assert_eq!(enter("b", "fa").match_count, 1);
        bench.index_folder("");
        let answer = run_blocking_on(&query, &test_volume_id(VOLUME_ID))
            .expect("indexed")
            .expect("the search runs");
        assert!(
            found(&answer).contains(&"a/fa".to_string()),
            "{:?}",
            query.include_paths
        );
    }
}

/// In the middle of a walk over more folders than typing may look at, it finds what the index has all the
/// same.
#[test]
fn typing_in_the_middle_of_a_long_walk_finds_what_is_listed() {
    let bench = Bench::with(&drive_of(&[("a/fa", 1), ("b/fa", 2)]));
    bench.index_folder("b");
    // The root is listed and its thousands of folders are known by name, as a walk leaves them.
    let db = bench.data.path().join(format!("index-{VOLUME_ID}.db"));
    let conn = IndexStore::open_write_connection(&db).expect("write connection");
    conn.execute_batch(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 10100)
         INSERT INTO entries (parent_id, name, name_folded, is_directory) SELECT 1, 'w' || i, 'w' || i, 1 FROM n;
         UPDATE entries SET listed_epoch = 1 WHERE id = 1;",
    )
    .expect("a walk's rows");
    assert_eq!(typed(query("", "w10100")).total_count, 1);

    conn.execute_batch(
        "UPDATE entries SET listed_epoch = 1 WHERE parent_id = 1 AND name = 'w1';
         INSERT INTO entries (parent_id, name, name_folded) SELECT id, 'late', 'late' FROM entries WHERE name = 'w1';",
    )
    .expect("a folder listed");
    assert_eq!(found(&typed(query("", "late"))), ["w1/late"]);
}

// ── A volume that won't be read ──────────────────────────────────────

/// A read of one folder is going on, and by the time a search wants another one too the drive can't be read.
#[test]
fn a_folder_nobody_may_read_is_missing_even_beside_one_being_read() {
    let bench = Bench::with(&drive_of(&[("s/one.txt", 1), ("t/two.txt", 2)]));
    bench.drive.hold("s");
    let first =
        std::thread::spawn(|| run_live_as("first", RunOrigin::Agent, query("s", "txt"), &test_volume_id(VOLUME_ID)));
    bench.drive.wait_until_held();
    let server = Drive {
        is_server: true,
        ..Arc::into_inner(Drive::holding(&drive_of(&[]))).expect("nobody else has it")
    };
    bench
        .volumes
        .register(&test_volume_id(VOLUME_ID), Arc::new(server) as Arc<dyn Volume>);
    let both = std::thread::spawn(|| enter_and_hear(&["s", "t"], "txt"));
    cmdr_fs::testing::wait_until(PATIENCE, "both to be on the read", || {
        grounds_of(&test_volume_id(VOLUME_ID))
            .iter()
            .any(|ground| ground.state.lock_ignore_poison().followers.len() == 2)
    });
    bench.drive.let_go();
    let (paths, coverage) = both.join().expect("it ends");
    assert_eq!(paths, ["s/one.txt"]);
    assert_eq!(coverage.walk, WalkEnding::Interrupted, "`t` was never read");
    assert_eq!(first.join().expect("it ends").walk, WalkEnding::Completed);
}
