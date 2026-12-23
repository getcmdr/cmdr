//! An item picked itself whose path is past `MAX_PATH` (260 characters, the NUL included)
//! copies, moves, and deletes like any other: NTFS holds paths of 32,767, `std` opens them, and
//! the same file inside a picked folder always worked. A start used to refuse it, since the
//! plain spelling it holds was checked for the Shell's limit, which only the Recycle Bin has.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use crate::delete::delete_files_with_progress_inner;
use crate::event_sinks::CollectorEventSink;
use crate::mutation_error::MutationError;
use crate::testing::{TestOperations, app_path_of};
use crate::transfer::copy::copy_files_with_progress_inner;
use crate::transfer::move_op::move_files_with_progress_inner;
use crate::types::{TrashRefusalKind, WriteOperationConfig};
use crate::wire_paths::start_native;

/// A scratch folder holding `long.txt` past `MAX_PATH`, and an empty `dst`.
fn fixture() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let dir = tempfile::tempdir().expect("a temp folder");
    let mut deep = dir.path().join("src");
    while deep.as_os_str().len() < 300 {
        deep.push("a folder name of thirty chars.x");
    }
    fs::create_dir_all(&deep).expect("a deep folder");
    let file = deep.join("long.txt");
    fs::write(&file, "far down").expect("the file");
    let dst = dir.path().join("dst");
    fs::create_dir(&dst).expect("dst");
    let picked = start_native(&app_path_of(&file)).expect("a start takes a long path");
    (dir, picked, dst)
}

fn is_there(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

#[test]
fn a_file_past_max_path_copies_moves_and_deletes() {
    let (_dir, picked, dst) = fixture();
    let engine = TestOperations::new();
    let state = || Arc::new(engine.new_operation_state(Duration::ZERO));
    let (sink, config) = (CollectorEventSink::new(), WriteOperationConfig::default());
    let sources = [picked.clone()];

    copy_files_with_progress_inner(&sink, "op-copy", &state(), &sources, &dst, &config).expect("the copy");
    assert_eq!(fs::read_to_string(dst.join("long.txt")).expect("the copy"), "far down");
    fs::remove_file(dst.join("long.txt")).expect("clear the way");

    move_files_with_progress_inner(&sink, "op-move", &state(), &sources, &dst, &config).expect("the move");
    assert!(is_there(&dst.join("long.txt")) && !is_there(&picked));

    fs::rename(dst.join("long.txt"), &picked).expect("put it back");
    delete_files_with_progress_inner(&sink, "op-delete", &state(), &sources, &config).expect("the delete");
    assert!(!is_there(&picked));
}

/// The Shell takes no path past `MAX_PATH`, so the Recycle Bin still says no, and the item stays.
#[test]
fn a_file_past_max_path_is_refused_by_the_recycle_bin_and_stays() {
    let (_dir, picked, _) = fixture();
    let refused = crate::delete::trash::move_to_trash_sync(&picked);
    assert!(
        matches!(
            refused,
            Err(MutationError::TrashRefused {
                reason: TrashRefusalKind::Other,
                ..
            })
        ),
        "{refused:?}"
    );
    assert!(is_there(&picked));
}
