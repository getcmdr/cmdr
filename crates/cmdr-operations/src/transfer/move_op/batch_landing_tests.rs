//! The local move's twin of `../volume/batch_landing_tests.rs`: one name
//! selected from two folders lands twice in one batch.
//!
//! ❗ Regression anchor (#1691): the same-FS engine renamed the first `x.txt` in,
//! then let the second replace it under Overwrite, and the cross-FS engine did
//! the same after its sweep, so the first file's bytes were on neither side.
//! The later item is skipped (its source stays) and Rename keeps both. Both
//! engines, every cell: `../DETAILS.md` § "An item the batch itself placed".
#![cfg(unix)] // POSIX-only cells, as the rest of the local move matrix.

use super::test_support::{run_cross_fs_move, run_same_fs_move};
use crate::event_sinks::CollectorEventSink;
use crate::testing::TestOperations;
use crate::types::{ConflictResolution, WriteOperationConfig, WriteOperationError};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

const FIRST: &str = "FIRST";
const SECOND: &str = "SECOND, THE LONGER ONE";

/// Every file's content under `dir`, recursively.
fn contents_under(dir: &Path) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    let mut folders = vec![dir.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(&folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
            } else {
                found.insert(fs::read_to_string(&path).unwrap());
            }
        }
    }
    found
}

fn both() -> BTreeSet<String> {
    BTreeSet::from([FIRST.to_owned(), SECOND.to_owned()])
}

/// Moves `/src/a/<leaf>` and `/src/b/<leaf>` into an empty `/dst` under
/// `policy` on the given engine, and answers what survives anywhere.
fn move_one_name_twice(cross_fs: bool, policy: ConflictResolution, folders: bool) -> (BTreeSet<String>, usize) {
    let engine = TestOperations::new();
    let tmp = tempfile::tempdir().unwrap();
    let (src, dst) = (tmp.path().join("src"), tmp.path().join("dst"));
    fs::create_dir_all(&dst).unwrap();
    let mut sources = Vec::new();
    for (dir, content) in [("a", FIRST), ("b", SECOND)] {
        let parent = src.join(dir);
        let source = if folders {
            fs::create_dir_all(parent.join("album")).unwrap();
            fs::write(parent.join("album/x.txt"), content).unwrap();
            parent.join("album")
        } else {
            fs::create_dir_all(&parent).unwrap();
            fs::write(parent.join("x.txt"), content).unwrap();
            parent.join("x.txt")
        };
        sources.push(source);
    }
    let op_id = format!("batch-landing-{cross_fs}-{policy:?}-{folders}");
    let run = if cross_fs {
        run_cross_fs_move(&engine, &sources, &dst, policy, &op_id)
    } else {
        run_same_fs_move(&engine, &sources, &dst, policy, &op_id)
    };
    let events = run.unwrap_or_else(|e| panic!("{op_id}: {e:?}"));
    let prompts = events.conflicts.lock().unwrap().len();
    (contents_under(tmp.path()), prompts)
}

#[test]
fn a_local_move_of_one_name_from_two_folders_keeps_both_under_every_policy() {
    for cross_fs in [false, true] {
        for policy in [
            ConflictResolution::Overwrite,
            ConflictResolution::OverwriteSmaller,
            ConflictResolution::Skip,
            ConflictResolution::Rename,
        ] {
            let (survivors, prompts) = move_one_name_twice(cross_fs, policy, false);
            assert_eq!(survivors, both(), "cross_fs={cross_fs} {policy:?}");
            assert_eq!(prompts, 0, "cross_fs={cross_fs} {policy:?}: nobody is asked");
        }
    }
}

/// Under Stop nobody is asked either: the dialog would offer an Overwrite that
/// can't be honored (the test sink has no answer, so a prompt would hang).
#[test]
fn a_local_move_of_one_name_from_two_folders_under_stop_skips_without_asking() {
    for cross_fs in [false, true] {
        let (survivors, prompts) = move_one_name_twice(cross_fs, ConflictResolution::Stop, false);
        assert_eq!(survivors, both(), "cross_fs={cross_fs}");
        assert_eq!(prompts, 0, "cross_fs={cross_fs}");
    }
}

/// Two same-named folders merge, and the files inside clash one level down.
#[test]
fn a_local_move_of_one_folder_name_from_two_folders_keeps_both_files_inside() {
    for cross_fs in [false, true] {
        for policy in [ConflictResolution::Overwrite, ConflictResolution::Rename] {
            let (survivors, _) = move_one_name_twice(cross_fs, policy, true);
            assert_eq!(survivors, both(), "cross_fs={cross_fs} {policy:?}");
        }
    }
}

/// ❗ Regression anchor (#1692): the cross-FS engine staged every source at
/// `staging/<leaf>`, so the second `x.txt`'s Rename pick inside staging
/// (`x (1).txt`) was never where Phase 3 looked, and the move stopped with
/// `SourceNotFound`. Under Rename both land at the destination, beside each
/// other, and both sources go, as on the same-FS engine.
#[test]
fn a_local_move_of_one_name_from_two_folders_under_rename_lands_both_and_takes_both_sources() {
    for cross_fs in [false, true] {
        let engine = TestOperations::new();
        let tmp = tempfile::tempdir().unwrap();
        let (src, dst) = (tmp.path().join("src"), tmp.path().join("dst"));
        fs::create_dir_all(&dst).unwrap();
        let mut sources = Vec::new();
        for (dir, content) in [("a", FIRST), ("b", SECOND)] {
            fs::create_dir_all(src.join(dir)).unwrap();
            fs::write(src.join(dir).join("x.txt"), content).unwrap();
            sources.push(src.join(dir).join("x.txt"));
        }
        let op_id = format!("batch-landing-rename-{cross_fs}");
        let run = if cross_fs {
            run_cross_fs_move(&engine, &sources, &dst, ConflictResolution::Rename, &op_id)
        } else {
            run_same_fs_move(&engine, &sources, &dst, ConflictResolution::Rename, &op_id)
        };
        run.unwrap_or_else(|e| panic!("{op_id}: {e:?}"));
        assert_eq!(contents_under(&dst), both(), "{op_id}: both landed");
        assert!(dst.join("x.txt").exists() && dst.join("x (1).txt").exists(), "{op_id}");
        assert!(contents_under(&src).is_empty(), "{op_id}: both sources went");
    }
}

/// A local copy loses nothing here (its sources stay), and follows the same
/// rule: the later item doesn't replace the one the copy just landed.
#[test]
fn a_local_copy_of_one_name_from_two_folders_keeps_the_first_landing() {
    let engine = TestOperations::new();
    let tmp = tempfile::tempdir().unwrap();
    let (a, b, dst) = (tmp.path().join("a"), tmp.path().join("b"), tmp.path().join("dst"));
    for dir in [&a, &b, &dst] {
        fs::create_dir_all(dir).unwrap();
    }
    fs::write(a.join("x.txt"), FIRST).unwrap();
    fs::write(b.join("x.txt"), SECOND).unwrap();
    let events = run_local_copy(
        &engine,
        &[a.join("x.txt"), b.join("x.txt")],
        &dst,
        ConflictResolution::Overwrite,
        "batch-landing-local-copy",
    )
    .unwrap();

    assert_eq!(fs::read_to_string(dst.join("x.txt")).unwrap(), FIRST);
    assert_eq!(contents_under(tmp.path()), both(), "both sources stay");
    assert_eq!(events.complete.lock().unwrap()[0].files_skipped, 1);
}

/// Copies `sources` into `dst` with the local engine.
fn run_local_copy(
    engine: &TestOperations,
    sources: &[PathBuf],
    dst: &Path,
    policy: ConflictResolution,
    op_id: &str,
) -> Result<Arc<CollectorEventSink>, WriteOperationError> {
    let state = Arc::new(engine.new_operation_state(Duration::from_millis(200)));
    let events = Arc::new(CollectorEventSink::new());
    let config = WriteOperationConfig {
        conflict_resolution: policy,
        ..WriteOperationConfig::default()
    };
    crate::transfer::copy::copy_files_with_progress_inner(&*events, op_id, &state, sources, dst, &config)?;
    Ok(events)
}

/// ❗ Regression anchor: the set of landings was asked for the exact spelling, so on a disk that takes
/// `x.txt` for `X.TXT` the second file didn't know the first one's landing, and the person was asked.
/// Their Overwrite then replaced a file they had picked, with its source already gone.
#[test]
fn a_local_move_or_copy_of_two_spellings_of_one_name_keeps_both() {
    let spellings = [("X.TXT", "x.txt"), ("caf\u{e9}.txt", "cafe\u{301}.txt")];
    for (first, second) in spellings {
        for in_folders in [false, true] {
            for policy in [
                ConflictResolution::Overwrite,
                ConflictResolution::Stop,
                ConflictResolution::Rename,
            ] {
                for engine_name in ["same-fs", "cross-fs", "copy"] {
                    let engine = TestOperations::new();
                    let tmp = tempfile::tempdir().unwrap();
                    let (src, dst) = (tmp.path().join("src"), tmp.path().join("dst"));
                    fs::create_dir_all(&dst).unwrap();
                    let mut sources = Vec::new();
                    for (dir, name, content) in [("a", first, FIRST), ("b", second, SECOND)] {
                        let source = src.join(dir).join(name);
                        // As a file, or as a folder whose own name is spelled two ways.
                        let file = if in_folders {
                            source.join("in.txt")
                        } else {
                            source.clone()
                        };
                        fs::create_dir_all(file.parent().unwrap()).unwrap();
                        fs::write(file, content).unwrap();
                        sources.push(source);
                    }
                    let op_id = format!("spellings-{engine_name}-{policy:?}-{in_folders}");
                    let run = match engine_name {
                        "same-fs" => run_same_fs_move(&engine, &sources, &dst, policy, &op_id),
                        "cross-fs" => run_cross_fs_move(&engine, &sources, &dst, policy, &op_id),
                        _ => run_local_copy(&engine, &sources, &dst, policy, &op_id),
                    };
                    let events = run.unwrap_or_else(|e| panic!("{op_id}: {e:?}"));
                    assert_eq!(contents_under(tmp.path()), both(), "{op_id} {first}");
                    assert!(
                        contents_under(&dst).contains(FIRST),
                        "{op_id} {first}: the first landing stays"
                    );
                    assert_eq!(
                        events.conflicts.lock().unwrap().len(),
                        0,
                        "{op_id} {first}: nobody is asked"
                    );
                }
            }
        }
    }
}
