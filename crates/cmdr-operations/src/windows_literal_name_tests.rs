//! A file whose name Win32 would rewrite (a trailing period or space, a device name) next to
//! the neighbor Win32 would reach instead: `notes.` beside `notes`, `aux.txt` beside nothing
//! (#1842). Every operation acts on the file it was asked about, ❌ never on the neighbor, the
//! worst outcome: a delete of `notes.` that takes `notes`.
//!
//! Each cell checks both ways such a name reaches the engine: named by the person (the
//! start's crossing, `wire_paths::start_native`) and met on a walk inside an ordinary folder.
//! The fixtures are made and read back through `\\?\` paths, so what they say doesn't rest on
//! the code under test. `C:` is NTFS on the Windows lane; Wine keeps the names apart too.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use cmdr_operation_log::rollback::{execute_rollback, rollback_operation};
use cmdr_operation_log::types::{ExecutionStatus, Initiator, OpKind, OperationId};

use crate::delete::delete_files_with_progress_inner;
use crate::event_sinks::CollectorEventSink;
use crate::host::testing::FakeVolumes;
use crate::journal;
use crate::mutation_error::MutationError;
use crate::rollback::Reversal;
use crate::testing::{TestOperationLog, TestOperations, app_path_of, rename_target};
use crate::transfer::conflict_responder_test_support::ConflictResponderSink;
use crate::transfer::copy::copy_files_with_progress_inner;
use crate::transfer::move_op::move_files_with_progress_inner;
use crate::transfer::move_op::test_support::run_cross_fs_move;
use crate::types::{ConflictResolution, TransferLeaves, TrashRefusalKind, WriteOperationConfig, WriteOperationError};
use crate::wire_paths::start_native;

/// Names a plain Win32 path can't say, each with the name it reaches instead (`None`: a device).
const NAMES: [(&str, Option<&str>); 4] = [
    ("notes.", Some("notes")),
    ("spaced ", Some("spaced")),
    ("both. .", Some("both")),
    ("aux.txt", None),
];

/// `path`, verbatim: the test's own way to the exact file.
fn exact(path: &Path) -> PathBuf {
    app_path_of(path).to_native().expect("a drive path")
}

/// A scratch folder holding `src/work/` with every [`NAMES`] file ("the odd <name>"), its
/// neighbor ("the neighbor <name>"), and the folder `sub.` (holding `in.txt`) beside `sub`
/// (holding `in.txt`), plus an empty `dst/`.
struct Fixture {
    _dir: tempfile::TempDir,
    work: PathBuf,
    dst: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("a temp folder");
        let work = dir.path().join("src").join("work");
        let dst = dir.path().join("dst");
        fs::create_dir_all(&work).expect("work");
        fs::create_dir_all(&dst).expect("dst");
        let verbatim = exact(&work);
        for (name, neighbor) in NAMES {
            fs::write(verbatim.join(name), format!("the odd {name}")).expect("the odd file");
            if let Some(neighbor) = neighbor {
                fs::write(verbatim.join(neighbor), format!("the neighbor {neighbor}")).expect("its neighbor");
            }
        }
        for folder in ["sub.", "sub"] {
            fs::create_dir(verbatim.join(folder)).expect("a folder");
            fs::write(verbatim.join(folder).join("in.txt"), format!("inside {folder}")).expect("its file");
        }
        Self { _dir: dir, work, dst }
    }

    /// `name` in `work` as a start hands it to the engine.
    fn source(&self, name: &str) -> PathBuf {
        engine_path(&self.work, name)
    }
}

/// `dir/name` through the start's own crossing.
fn engine_path(dir: &Path, name: &str) -> PathBuf {
    let app = app_path_of(&exact(dir).join(name));
    start_native(&app).unwrap_or_else(|e| panic!("a start takes {name:?}: {e:?}"))
}

/// Every file under `dir`, as (path below it, contents), read verbatim and sorted.
fn tree(dir: &Path) -> Vec<(String, String)> {
    fn into(dir: &Path, below: &str, out: &mut Vec<(String, String)>) {
        for entry in cmdr_fs::dir_read::read_dir(dir).expect("a listing") {
            let entry = entry.expect("an entry");
            let name = entry.file_name().into_string().expect("a text name");
            let at = dir.join(&name);
            if entry.file_type().expect("a kind").is_dir() {
                into(&at, &format!("{below}{name}/"), out);
            } else {
                out.push((format!("{below}{name}"), fs::read_to_string(&at).expect("its text")));
            }
        }
    }
    let mut out = Vec::new();
    into(&exact(dir), "", &mut out);
    out.sort();
    out
}

fn gone(dir: &Path, name: &str) -> bool {
    fs::symlink_metadata(exact(dir).join(name)).is_err()
}

fn overwriting() -> WriteOperationConfig {
    WriteOperationConfig {
        conflict_resolution: ConflictResolution::Overwrite,
        ..WriteOperationConfig::default()
    }
}

fn copy(sources: &[PathBuf], dst: &Path, config: &WriteOperationConfig) -> Result<(), WriteOperationError> {
    let engine = TestOperations::new();
    let state = Arc::new(engine.new_operation_state(Duration::ZERO));
    copy_files_with_progress_inner(&CollectorEventSink::new(), "op-literal", &state, sources, dst, config)
}

fn delete(sources: &[PathBuf]) -> Result<(), WriteOperationError> {
    let engine = TestOperations::new();
    let state = Arc::new(engine.new_operation_state(Duration::ZERO));
    delete_files_with_progress_inner(
        &CollectorEventSink::new(),
        "op-literal",
        &state,
        sources,
        &WriteOperationConfig::default(),
    )
}

/// The destination holds the neighbor already: "Overwrite" replaces the file of the same
/// name, ❌ never the neighbor.
#[test]
fn a_copy_lands_the_named_file_beside_its_neighbor() {
    let f = Fixture::new();
    fs::write(f.dst.join("notes"), "the person's notes").expect("the neighbor there");
    let sources: Vec<PathBuf> = NAMES.iter().map(|(name, _)| f.source(name)).collect();

    copy(&sources, &f.dst, &overwriting()).expect("the copy");

    let mut wanted: Vec<_> = NAMES
        .iter()
        .map(|(name, _)| ((*name).to_owned(), format!("the odd {name}")))
        .collect();
    wanted.push(("notes".to_owned(), "the person's notes".to_owned()));
    wanted.sort();
    assert_eq!(tree(&f.dst), wanted);
}

#[test]
fn a_copy_of_the_folder_holding_them_copies_each_file_as_itself() {
    let f = Fixture::new();
    let before = tree(&f.work);

    copy(std::slice::from_ref(&f.work), &f.dst, &overwriting()).expect("the copy");

    assert_eq!(tree(&f.dst.join("work")), before);
    assert_eq!(tree(&f.work), before, "the source stays");
}

/// The folder alone, with no device name in it: a walk that read `notes.` plainly would land
/// the neighbor's bytes under it and say it all went well.
#[test]
fn a_walk_reads_a_trailing_period_as_part_of_the_name() {
    let f = Fixture::new();
    fs::remove_file(exact(&f.work).join("aux.txt")).expect("no device name here");

    copy(std::slice::from_ref(&f.work), &f.dst, &overwriting()).expect("the copy");

    assert_eq!(tree(&f.dst.join("work")), tree(&f.work));
}

/// The copy dialog sends a single item's name along, so the source's own one is no new name; one
/// typed over it is, and lands only once the person has said so.
#[test]
fn a_typed_name_win32_rewrites_is_asked_about_and_the_items_own_is_not() {
    let f = Fixture::new();
    for (source, leaf, asked) in [("notes.", "notes.", 0), ("notes", "typed.", 1), ("sub", "nul", 1)] {
        let engine = TestOperations::new();
        let state = Arc::new(engine.new_operation_state(Duration::ZERO));
        let events = ConflictResponderSink::new(&state, ConflictResolution::Skip, false);
        let config = WriteOperationConfig {
            leaves: TransferLeaves::single(leaf),
            ..overwriting()
        };
        copy_files_with_progress_inner(&events, "op-literal", &state, &[f.source(source)], &f.dst, &config)
            .expect("the copy");
        assert_eq!(events.inner.conflicts.lock().unwrap().len(), asked, "{leaf:?}");
    }
    assert_eq!(tree(&f.dst), [("notes.".to_owned(), "the odd notes.".to_owned())]);
}

/// The same name at the destination clashes; its free name is made from it.
#[test]
fn a_kept_both_copy_numbers_the_name_it_copies() {
    let f = Fixture::new();
    fs::write(exact(&f.dst).join("notes."), "already there").expect("the clash");
    let config = WriteOperationConfig {
        conflict_resolution: ConflictResolution::Rename,
        ..WriteOperationConfig::default()
    };

    copy(&[f.source("notes.")], &f.dst, &config).expect("the copy");

    let landed = tree(&f.dst);
    assert_eq!(landed.len(), 2, "{landed:?}");
    assert!(
        landed.contains(&("notes.".to_owned(), "already there".to_owned())),
        "{landed:?}"
    );
    assert!(landed.iter().any(|(_, text)| text == "the odd notes."), "{landed:?}");
}

#[test]
fn a_move_on_one_drive_takes_the_named_items_and_leaves_their_neighbors() {
    let f = Fixture::new();
    let engine = TestOperations::new();
    let state = Arc::new(engine.new_operation_state(Duration::ZERO));

    move_files_with_progress_inner(
        &CollectorEventSink::new(),
        "op-literal",
        &state,
        &[f.source("notes."), f.source("aux.txt"), f.source("sub.")],
        &f.dst,
        &WriteOperationConfig::default(),
    )
    .expect("the move");

    assert_eq!(
        tree(&f.dst),
        [
            ("aux.txt".to_owned(), "the odd aux.txt".to_owned()),
            ("notes.".to_owned(), "the odd notes.".to_owned()),
            ("sub./in.txt".to_owned(), "inside sub.".to_owned()),
        ]
    );
    for name in ["notes.", "aux.txt", "sub."] {
        assert!(gone(&f.work, name), "{name:?} left");
    }
    assert!(!gone(&f.work, "notes") && !gone(&f.work, "sub"), "the neighbors stay");
}

/// The engine a move between two drives takes: copy, land, then delete the originals.
#[test]
fn a_move_between_drives_deletes_the_originals_it_copied_and_never_a_neighbor() {
    let f = Fixture::new();
    let engine = TestOperations::new();

    let sources = [f.source("notes."), f.source("sub.")];
    run_cross_fs_move(&engine, &sources, &f.dst, ConflictResolution::Stop, "op-literal").expect("the move");

    assert_eq!(
        tree(&f.dst),
        [
            ("notes.".to_owned(), "the odd notes.".to_owned()),
            ("sub./in.txt".to_owned(), "inside sub.".to_owned()),
        ]
    );
    assert!(gone(&f.work, "notes.") && gone(&f.work, "sub."));
    assert!(!gone(&f.work, "notes") && !gone(&f.work, "sub"), "the neighbors stay");
}

#[test]
fn a_delete_takes_the_named_items_and_leaves_their_neighbors() {
    let f = Fixture::new();
    let mut sources: Vec<PathBuf> = NAMES.iter().map(|(name, _)| f.source(name)).collect();
    sources.push(f.source("sub."));

    delete(&sources).expect("the delete");

    assert_eq!(
        tree(&f.work),
        [
            ("both".to_owned(), "the neighbor both".to_owned()),
            ("notes".to_owned(), "the neighbor notes".to_owned()),
            ("spaced".to_owned(), "the neighbor spaced".to_owned()),
            ("sub/in.txt".to_owned(), "inside sub".to_owned()),
        ]
    );
}

#[test]
fn a_delete_of_the_folder_holding_them_takes_it_whole() {
    let f = Fixture::new();
    delete(std::slice::from_ref(&f.work)).expect("the delete");
    assert!(gone(f.work.parent().expect("src"), "work"));
}

/// The way to get rid of such a name: F2 on it. Its neighbor's name is taken, ❌ never the same
/// file, and a free name moves only the file that was renamed.
#[tokio::test]
async fn a_rename_takes_the_named_file_and_refuses_its_neighbors_name() {
    let f = Fixture::new();
    let engine = TestOperations::new();
    engine.register_local_root();
    let rename = async |to: &str, force: bool| {
        engine
            .rename_managed(
                app_path_of(&exact(&f.work).join("notes.")),
                rename_target(&app_path_of(&exact(&f.work).join(to))),
                force,
                "root".to_string(),
                Initiator::User,
            )
            .await
    };

    let taken = rename("notes", false).await;
    assert!(matches!(taken, Err(MutationError::AlreadyExists { .. })), "{taken:?}");
    rename("fixed.txt", false).await.expect("a free name");

    let after = tree(&f.work);
    assert!(gone(&f.work, "notes."));
    assert!(
        after.contains(&("fixed.txt".to_owned(), "the odd notes.".to_owned())),
        "{after:?}"
    );
    assert!(
        after.contains(&("notes".to_owned(), "the neighbor notes".to_owned())),
        "{after:?}"
    );
}

/// The Shell takes no path that names such a file, so nothing is recycled, the neighbor
/// included, and the refusal says it's the name.
#[test]
fn the_recycle_bin_refuses_the_name_and_touches_nothing() {
    let f = Fixture::new();
    let before = tree(&f.work);
    for name in ["notes.", "spaced ", "aux.txt", "sub."] {
        let refused = crate::delete::trash::move_to_trash_sync(&f.source(name));
        assert!(
            matches!(
                refused,
                Err(MutationError::TrashRefused {
                    reason: TrashRefusalKind::NameNotRecyclable,
                    ..
                })
            ),
            "{name:?}: {refused:?}"
        );
    }
    assert_eq!(tree(&f.work), before);
}

/// The person's undo of a copy and of a move, through the journal: it reverses the odd
/// file, and a neighbor with the same bytes and dates stays.
#[tokio::test]
async fn an_undo_reverses_the_named_file_and_leaves_its_neighbor() {
    for kind in [OpKind::Copy, OpKind::Move] {
        let f = Fixture::new();
        fs::write(f.dst.join("notes"), "the odd notes.").expect("a neighbor with the same bytes");
        let log = TestOperationLog::new("literal-name-undo");
        let engine = TestOperations::journaling_into(&log);
        let state = Arc::new(engine.new_operation_state(Duration::ZERO));
        journal::open_local_op(
            state.scope(),
            &OperationId::from_wire("op"),
            kind,
            Initiator::User,
            1,
            Some("root"),
        );
        let (sink, config) = (CollectorEventSink::new(), WriteOperationConfig::default());
        let sources = [f.source("notes.")];
        if kind == OpKind::Move {
            move_files_with_progress_inner(&sink, "op", &state, &sources, &f.dst, &config)
        } else {
            copy_files_with_progress_inner(&sink, "op", &state, &sources, &f.dst, &config)
        }
        .expect("the operation");
        journal::finalize_op_recorded(state.scope(), kind, ExecutionStatus::Done, &state.endings);
        assert!(!gone(&f.dst, "notes."), "{kind:?} landed it");

        let volumes = FakeVolumes::default();
        volumes.register("root", crate::host::testing::scratch_disk_root());
        let plan =
            rollback_operation(&volumes, log.writer(), &OperationId::from_wire("op"), |_| Ok(())).expect("it reverses");
        let reversal = Reversal::on(&engine, "literal-name-undo");
        let report = execute_rollback(
            &volumes,
            log.writer(),
            &plan.original,
            &plan.inverse_op_id,
            Initiator::User,
            reversal.runner(),
        )
        .await;

        assert_eq!((report.reversed, report.skipped), (1, 0), "{kind:?}: {report:?}");
        assert!(gone(&f.dst, "notes."), "{kind:?}: the landed file left");
        assert!(!gone(&f.dst, "notes"), "{kind:?}: the neighbor there stays");
        assert_eq!(
            fs::read_to_string(exact(&f.work).join("notes.")).expect("the original"),
            "the odd notes."
        );
        assert_eq!(
            fs::read_to_string(exact(&f.work).join("notes")).expect("its neighbor"),
            "the neighbor notes"
        );
    }
}
