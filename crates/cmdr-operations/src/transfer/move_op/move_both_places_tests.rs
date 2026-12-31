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

/// ❗ The history offers the older move too: what the later one finished has no original left, so its copy
/// is the only file.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn undoing_the_stopped_move_alone_loses_nothing_that_the_rest_finished() {
    let mut fixture = MoveLoop::new("op-first");
    let names = ["a.txt", "b.txt", "c.txt"];
    let sources = names.map(|name| fixture.write(&format!("src/{name}"), name.as_bytes()));
    let before = stopped(&fixture, &sources);
    move_the_rest(&mut fixture, "op-rest", before, &sources);

    fixture.op_id = "op-first".to_owned();
    let undo = fixture.attempt_rollback().await;

    for name in names {
        let stands = ["src", "dst"].map(|folder| fixture.exists(&format!("{folder}/{name}")));
        assert!(stands.contains(&true), "❗ {name}: {undo:?}");
    }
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

/// A link that was in both places has its row, so an undo of the rest brings it home, still leading where it did.
#[cfg(unix)] // Making a symlink takes a privilege on Windows.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_rest_of_a_link_finishes_and_undoes() {
    let mut fixture = MoveLoop::new("op-first");
    let mut sources = vec![fixture.write("src/a.txt", b"a")];
    let target = fixture.write("elsewhere/x.txt", b"behind");
    // Loose ones: a folder's rest merges, which ends the undo.
    for link in ["src/one", "src/two"] {
        std::os::unix::fs::symlink(&target, fixture.path(link)).expect("a link");
        sources.push(fixture.path(link));
    }
    let before = stopped(&fixture, &sources);
    assert_eq!(fixture.names_in("src"), ["one", "two"]);

    move_the_rest(&mut fixture, "op-rest", before, &sources);

    assert_eq!(fixture.names_in("src"), Vec::<String>::new(), "❗ nothing is left");
    assert_eq!(std::fs::read(&target).expect("❗ it stays"), b"behind");

    let undo = fixture.attempt_rollback().await.expect("it can be undone");
    assert_eq!(undo.skipped, 0, "{undo:?}");
    for link in ["src/one", "src/two"] {
        let leads_to = std::fs::read_link(fixture.path(link)).expect("❗ home again");
        assert_eq!(leads_to, target, "{link}");
    }
}

/// ❗ A folder's flags and a file's ACL go on after everything is in place. A move that stops before
/// that owes them to what landed, since its originals, the only ones to wear them, go now.
#[cfg(target_os = "macos")]
#[test]
fn what_a_stopped_move_landed_wears_all_its_originals_did() {
    use crate::ArmedConflict;
    use crate::event_sinks::OperationEventSink;
    use crate::host::SinkDecorator;
    use crate::testing::TestOperations;
    use cmdr_fs::testing::metadata_fixture::{add_acl_entry, has_acl, set_flags};
    use cmdr_operation_log::types::OperationId;
    use std::os::macos::fs::MetadataExt as _;

    /// Presses Cancel at the first clash.
    struct CancelsAtAClash<'a> {
        inner: CollectorEventSink,
        engine: &'a TestOperations,
    }

    impl SinkDecorator for CancelsAtAClash<'_> {
        fn inner(&self) -> &dyn OperationEventSink {
            &self.inner
        }
        fn emit_conflict(&self, event: ArmedConflict) {
            let id = OperationId::from_wire(event.operation_id.as_str());
            self.engine.cancel_write_operation(&id, false);
        }
    }

    let mut fixture = MoveLoop::new("op-first");
    let shared = fixture.write("src/folder/shared.txt", b"s");
    add_acl_entry(&shared, "everyone allow read");
    set_flags(&fixture.path("src/folder"), libc::UF_HIDDEN);
    let clash = fixture.write("src/z.txt", b"mine");
    add_acl_entry(&clash, "everyone allow read");
    fixture.write("dst/z.txt", b"someone else's");
    let sources = [fixture.path("src/folder"), clash];
    let state = fixture.state();
    let registered = fixture.engine.register_state(&fixture.op_id, Arc::clone(&state));
    let events = CancelsAtAClash {
        inner: CollectorEventSink::new(),
        engine: &fixture.engine,
    };
    let result = fixture.move_cross_fs_on(&state, &events, &sources, &fixture.path("dst"));
    assert!(
        matches!(result, Err(WriteOperationError::Cancelled { .. })),
        "{result:?}"
    );
    assert!(
        fixture.exists("dst/folder/shared.txt"),
        "it stopped after the folder landed"
    );
    assert!(!has_acl(&fixture.path("dst/z.txt")), "someone else's");
    let before = state.placed.all_so_far();
    drop(registered);

    move_the_rest(&mut fixture, "op-rest", before, &sources[..1]);

    assert!(!fixture.exists("src/folder"), "it's finished");
    assert!(has_acl(&fixture.path("dst/folder/shared.txt")), "❗ who may read it");
    let folder = std::fs::metadata(fixture.path("dst/folder")).expect("it landed");
    assert_ne!(folder.st_flags() & libc::UF_HIDDEN, 0, "❗ hidden");
}
