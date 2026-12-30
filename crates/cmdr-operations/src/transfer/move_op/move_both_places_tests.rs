//! What a stopped local move brought is known file by file, so "Move the rest" finishes them
//! (`both_places.rs`), and both moves can be undone. On `move_journal_tests.rs`' rig.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use cmdr_operation_log::types::RollbackState;

use super::journal_tests::MoveLoop;
use super::move_stopped_count_tests::CancelsAfterTheFirstOriginal;
use crate::event_sinks::CollectorEventSink;
use crate::types::{Brought, WriteOperationError};

/// Moves `sources` into `dst` and stops once the first of them is gone. What it brought.
fn stopped(fixture: &MoveLoop, sources: &[PathBuf]) -> Arc<Brought> {
    std::fs::create_dir_all(fixture.path("dst")).expect("mk dst");
    let state = fixture.state();
    let _registered = fixture.engine.register_state(&fixture.op_id, Arc::clone(&state));
    let events = CancelsAfterTheFirstOriginal {
        inner: CollectorEventSink::new(),
        engine: &fixture.engine,
    };
    let result = fixture.move_cross_fs_on(&state, &events, sources, &fixture.path("dst"));
    assert!(
        matches!(result, Err(WriteOperationError::Cancelled { .. })),
        "{result:?}"
    );
    state.placed.all_so_far()
}

/// "Move the rest", as the operation `op_id`.
fn move_the_rest(fixture: &mut MoveLoop, op_id: &str, before: Arc<Brought>, sources: &[PathBuf]) {
    fixture.op_id = op_id.to_owned();
    let state = fixture.state();
    state.placed.before.set(before).expect("a fresh state");
    let left: Vec<PathBuf> = sources.iter().filter(|source| source.exists()).cloned().collect();
    let events = CollectorEventSink::new();
    fixture
        .move_cross_fs_on(&state, &events, &left, &fixture.path("dst"))
        .expect("it goes through");
}

/// ❗ Two undos, the later move's first, as the history offers them.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_rest_of_loose_files_finishes_and_both_moves_undo() {
    let mut fixture = MoveLoop::new("op-first");
    let names = ["a.txt", "b.txt", "c.txt"];
    let sources = names.map(|name| fixture.write(&format!("src/{name}"), name.as_bytes()));
    let before = stopped(&fixture, &sources);
    assert_eq!(fixture.names_in("src"), ["b.txt", "c.txt"]);

    move_the_rest(&mut fixture, "op-rest", before, &sources);

    assert_eq!(fixture.names_in("src"), Vec::<String>::new(), "❗ both originals went");
    assert_eq!(fixture.names_in("dst"), names);
    let row = fixture.op_row();
    assert_eq!((row.items_done, row.rollback_state), (2, RollbackState::Rollbackable));

    let undo = fixture.attempt_rollback().await.expect("it can be undone");
    assert_eq!(undo.skipped, 0, "{undo:?}");
    assert_eq!(fixture.names_in("src"), ["b.txt", "c.txt"]);
    assert_eq!(fixture.names_in("dst"), ["a.txt"]);

    fixture.op_id = "op-first".to_owned();
    fixture.attempt_rollback().await.expect("it can be undone");
    assert_eq!(fixture.names_in("src"), names, "everything is home");
}

/// A folder lands by one rename, and what's in it is known by name all the same.
#[test]
fn the_rest_of_a_folder_finishes_the_files_in_it() {
    let mut fixture = MoveLoop::new("op-first");
    let mut sources = vec![fixture.write("src/a.txt", b"a")];
    fixture.write("src/folder/inner/b.txt", b"b");
    fixture.write("src/folder/c.txt", b"c");
    sources.push(fixture.path("src/folder"));
    // And one that merges, where its file took another place.
    fixture.write("src/merged/d.txt", b"d");
    fixture.write("dst/merged/theirs.txt", b"theirs");
    sources.push(fixture.path("src/merged"));
    let before = stopped(&fixture, &sources);
    let brought = |file: &str| {
        let place = fixture.path("dst").join(file);
        before.place_of(&fixture.path("src").join(file), &place).is_some()
    };
    assert!(brought("folder/inner/b.txt") && brought("merged/d.txt"), "{before:?}");

    move_the_rest(&mut fixture, "op-rest", before, &sources);

    assert_eq!(fixture.names_in("src"), Vec::<String>::new(), "❗ nothing is left");
    for landed in [
        "a.txt",
        "folder/inner/b.txt",
        "folder/c.txt",
        "merged/d.txt",
        "merged/theirs.txt",
    ] {
        assert!(
            fixture.exists(&Path::new("dst").join(landed).to_string_lossy()),
            "❗ {landed}"
        );
    }
}
