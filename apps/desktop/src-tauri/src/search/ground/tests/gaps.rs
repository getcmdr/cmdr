//! What memory is missing, and that an answer from it never passes for a whole one.

use super::*;
use crate::search::execute::testing::run_live_into;
use crate::search::live::events::CollectorSearchEventSink;
use cmdr_fs::testing::test_volume_id;
use cmdr_search::run::SearchRunCoverage;

/// Enter, and everything the note above the results is made of.
pub(super) fn enter_and_hear(folders: &[&str], pattern: &str) -> (Vec<String>, SearchRunCoverage) {
    let mut query = query("", pattern);
    query.include_paths = Some(folders.iter().map(|folder| at(folder)).collect());
    let sink = CollectorSearchEventSink::default();
    let ran = run_live_into("heard", RunOrigin::Dialog { order: 1 }, query, VOLUME_ID, &sink);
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

// ── A volume that won't be read ──────────────────────────────────────

/// A read of one folder is going on, and by the time a search wants another one too the drive can't be read.
#[test]
fn a_folder_nobody_may_read_is_missing_even_beside_one_being_read() {
    let bench = Bench::with(&drive_of(&[("s/one.txt", 1), ("t/two.txt", 2)]));
    bench.drive.hold("s");
    let first = std::thread::spawn(|| run_live_as("first", RunOrigin::Agent, query("s", "txt"), VOLUME_ID));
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
        grounds_of(VOLUME_ID)
            .iter()
            .any(|ground| ground.state.lock_ignore_poison().followers.len() == 2)
    });
    bench.drive.let_go();
    let (paths, coverage) = both.join().expect("it ends");
    assert_eq!(paths, ["s/one.txt"]);
    assert_eq!(coverage.walk, WalkEnding::Interrupted, "`t` was never read");
    assert_eq!(first.join().expect("it ends").walk, WalkEnding::Completed);
}
