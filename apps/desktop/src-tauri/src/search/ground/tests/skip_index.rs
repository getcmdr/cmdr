//! "Don't use the index": one search that reads the disk where the index has an answer too, for when that
//! answer is wrong.

use super::gaps::hear;
use super::*;
use crate::search::live::CoverageKind;
use cmdr_search::run::SearchRunError;

fn skipping(folder: &str, pattern: &str) -> SearchQuery {
    SearchQuery {
        skip_index: true,
        ..query(folder, pattern)
    }
}

/// An index that lists `s` and is wrong about it: one file went, one came, one grew.
fn a_wrong_index() -> Bench {
    let mut bench = Bench::with(&drive_of(&[("s/a/one.txt", 1), ("s/a/gone.txt", 2)]));
    bench.index_folder("s");
    bench.now_holds(&drive_of(&[("s/a/one.txt", 9), ("s/b/new.txt", 3)]));
    bench
}

#[test]
fn it_answers_with_what_the_disk_holds_and_nothing_of_the_index() {
    let bench = a_wrong_index();
    let stale = ["s/a/gone.txt", "s/a/one.txt"];
    assert_eq!(below_root(&enter("s", "txt").paths), stale, "the index's word");
    assert!(bench.drive.listed().is_empty());

    let (paths, coverage) = hear(skipping("s", "txt"));
    assert_eq!(paths, ["s/a/one.txt", "s/b/new.txt"]);
    assert_eq!(bench.drive.listed(), ["s", "s/a", "s/b"]);
    assert_eq!(
        (coverage.walk, coverage.kind),
        (WalkEnding::Completed, CoverageKind::Live)
    );
    assert!(coverage.unresolved_scopes.is_empty());

    // Its folder counts as any other match does, once.
    assert_eq!(hear(skipping("s", "s")).0, ["s"]);

    // For that search alone: the index answers the next one, as it stood.
    assert_eq!(below_root(&enter("s", "txt").paths), stale);
    assert_eq!(found(&typed(query("s", "txt"))), stale);
}

/// A file made since shows up, whichever search read the folder before: an ordinary one, or one like this.
#[test]
fn every_search_reads_the_disk_anew() {
    let bench = Bench::with(&drive_of(&[("s/a/one.txt", 1)]));
    assert_eq!(below_root(&enter("s", "txt").paths), ["s/a/one.txt"]);
    let mut there = vec!["s/a/one.txt".to_string()];
    for new in ["s/a/three.txt", "s/a/two.txt"] {
        tauri::async_runtime::block_on(
            bench
                .drive
                .inner
                .create_file(&AppPathBuf::from_wire(&at(new)).expect("a path"), b"x"),
        )
        .expect("a new file");
        there.push(new.to_string());
        bench.drive.listed();
        assert_eq!(hear(skipping("s", "txt")).0, there);
        assert_eq!(bench.drive.listed(), ["s", "s/a"]);
        // The rest of its rows are that read's too.
        assert_eq!(found(&typed(skipping("s", "txt"))), there);
    }
}

/// The next page and "Show all" ask the same question again, without reading.
#[test]
fn more_of_its_rows_come_from_what_it_read() {
    let bench = a_wrong_index();
    hear(skipping("s", "txt"));
    bench.drive.listed();
    let more = typed(skipping("s", "txt"));
    assert_eq!(found(&more), ["s/a/one.txt", "s/b/new.txt"]);
    assert_eq!(more.total_count, 2);
    assert!(bench.drive.listed().is_empty());

    // Where nothing was read there's nothing, and ❌ never the index's rows in its place.
    volumes::forget_volume_for_test(&test_volume_id(VOLUME_ID));
    forget_volume(&test_volume_id(VOLUME_ID));
    let nothing = typed(skipping("s", "txt"));
    assert!(nothing.entries.is_empty());
    assert_eq!(nothing.uncovered_scopes, [at("s")]);
}

#[test]
fn it_leaves_the_folders_cmdr_never_reads_alone() {
    let bench = Bench::with(&drive_of(&[("s/one.txt", 1), ("s/@eaDir/copy.txt", 2)]));
    bench.index_folder("s");
    let (paths, coverage) = hear(skipping("s", "txt"));
    assert_eq!(paths, ["s/one.txt"]);
    assert_eq!(coverage.declined, [at("s/@eaDir")]);
    assert_eq!(bench.drive.listed(), ["s"]);

    // Asked for by name too.
    let (paths, coverage) = hear(skipping("s/@eaDir", "txt"));
    assert!(paths.is_empty());
    assert_eq!(coverage.declined, [at("s/@eaDir")]);
    assert!(bench.drive.listed().is_empty());
}

/// With an index this drive's few rows would all be listed. A read of a whole drive for that isn't started.
#[test]
fn a_query_that_narrows_nothing_is_refused_as_for_any_read() {
    let bench = Bench::with(&drive_of(&[("s/one.txt", 1)]));
    bench.index_folder("s");
    let everything = SearchQuery {
        name_pattern: None,
        ..skipping("s", "")
    };
    let answer = run_live_collected(everything, None, PATIENCE).expect("one volume");
    assert!(
        matches!(
            answer.ending,
            AnswerEnding::Failed {
                error: SearchRunError::Query,
                ..
            }
        ),
        "{:?}",
        answer.ending
    );
    assert!(bench.drive.listed().is_empty());
}
