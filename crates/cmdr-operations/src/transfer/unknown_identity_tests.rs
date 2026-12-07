//! A transfer onto a taken name when the OS can't tell whether source and
//! destination are one file (`cmdr_fs::file_identity::Sameness::Unknown`, a
//! filesystem that reports no file id; `hide_identity_of` stands one in). The
//! rule, from `cmdr_fs::file_identity`'s module docs: it's an ordinary name clash,
//! so the person is asked, ❌ never a silent duplicate or "already in place"; and a
//! replace they then pick refuses (`CantTellIfSameFile`), since the two might be
//! one file. Runs on every OS: on Windows the identity is read by path.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use super::super::state::WriteOperationState;
use super::super::types::{ConflictResolution, WriteOperationConfig, WriteOperationError};
use super::conflict_responder_test_support::ConflictResponderSink;
use super::copy::copy_files_with_progress_inner;
use super::move_op::move_files_with_progress_inner;
use crate::testing::TestOperations;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::TestDir;

fn make_state(engine: &TestOperations) -> Arc<WriteOperationState> {
    Arc::new(engine.new_operation_state(Duration::from_millis(0)))
}

/// Child names of a directory, sorted.
fn dir_children(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .expect("dir should be readable")
        .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
        .collect();
    names.sort();
    names
}

/// `folder/photo.jpg` (already there) and `elsewhere/photo.jpg` (incoming), two
/// different files under one name. Answers `(dir, folder, existing, incoming)`.
fn plant_clash(name: &str) -> (TestDir, PathBuf, PathBuf, PathBuf) {
    let tmp = TestDir::new(&format!("unknown_identity_{name}_{}", uuid::Uuid::new_v4()));
    let folder = tmp.join("folder");
    let elsewhere = tmp.join("elsewhere");
    fs::create_dir_all(&folder).unwrap();
    fs::create_dir_all(&elsewhere).unwrap();
    let existing = folder.join("photo.jpg");
    let incoming = elsewhere.join("photo.jpg");
    fs::write(&existing, b"the one already there").unwrap();
    fs::write(&incoming, b"a different photo").unwrap();
    (tmp, folder, existing, incoming)
}

/// Copy: asked like any clash, ❌ not duplicated without a word; Keep both then
/// lands the new file beside the old one.
#[test]
fn a_copy_onto_a_name_it_cant_tell_from_its_source_asks() {
    let engine = TestOperations::new();
    let (_tmp, folder, existing, incoming) = plant_clash("copy_asks");
    let _unknown = cmdr_fs::testing::hide_identity_of(&[&incoming, &existing]);

    let state = make_state(&engine);
    let events = ConflictResponderSink::new(&state, ConflictResolution::Rename, false);
    copy_files_with_progress_inner(
        &events,
        "op-unknown-copy",
        &state,
        std::slice::from_ref(&incoming),
        &folder,
        &WriteOperationConfig::default(),
    )
    .expect("the copy succeeds");

    assert_eq!(
        events.inner.conflicts.lock_ignore_poison().len(),
        1,
        "the person was asked"
    );
    assert_eq!(dir_children(&folder), vec!["photo (1).jpg", "photo.jpg"]);
    assert_eq!(fs::read(&existing).unwrap(), b"the one already there");
    assert_eq!(fs::read(folder.join("photo (1).jpg")).unwrap(), b"a different photo");
}

/// Move: asked like any clash, ❌ not counted as already in place; Skip then
/// leaves both files where they were.
#[test]
fn a_move_onto_a_name_it_cant_tell_from_its_source_asks_and_skip_leaves_both() {
    let engine = TestOperations::new();
    let (_tmp, folder, existing, incoming) = plant_clash("move_skip");
    let _unknown = cmdr_fs::testing::hide_identity_of(&[&incoming, &existing]);

    let state = make_state(&engine);
    let events = ConflictResponderSink::new(&state, ConflictResolution::Skip, false);
    move_files_with_progress_inner(
        &events,
        "op-unknown-move-skip",
        &state,
        std::slice::from_ref(&incoming),
        &folder,
        &WriteOperationConfig::default(),
    )
    .expect("the move succeeds");

    assert_eq!(
        events.inner.conflicts.lock_ignore_poison().len(),
        1,
        "the person was asked"
    );
    assert_eq!(fs::read(&incoming).unwrap(), b"a different photo", "the source stays");
    assert_eq!(fs::read(&existing).unwrap(), b"the one already there");
}

/// Move, Keep both: the source lands beside the file already there.
#[test]
fn a_move_onto_a_name_it_cant_tell_from_its_source_keeps_both_when_asked_to() {
    let engine = TestOperations::new();
    let (_tmp, folder, existing, incoming) = plant_clash("move_rename");
    let _unknown = cmdr_fs::testing::hide_identity_of(&[&incoming, &existing]);

    let state = make_state(&engine);
    let events = ConflictResponderSink::new(&state, ConflictResolution::Rename, false);
    move_files_with_progress_inner(
        &events,
        "op-unknown-move-rename",
        &state,
        std::slice::from_ref(&incoming),
        &folder,
        &WriteOperationConfig::default(),
    )
    .expect("the move succeeds");

    assert_eq!(events.inner.conflicts.lock_ignore_poison().len(), 1);
    assert!(!incoming.exists(), "the source moved");
    assert_eq!(dir_children(&folder), vec!["photo (1).jpg", "photo.jpg"]);
    assert_eq!(fs::read(&existing).unwrap(), b"the one already there");
    assert_eq!(fs::read(folder.join("photo (1).jpg")).unwrap(), b"a different photo");
}

/// ❗ Move, Overwrite: the two might be one file, and replacing it (then deleting
/// the source) would lose it, so the move refuses and both files stay.
#[test]
fn a_move_overwrite_it_cant_tell_from_its_source_refuses() {
    let engine = TestOperations::new();
    let (_tmp, folder, existing, incoming) = plant_clash("move_overwrite");
    let _unknown = cmdr_fs::testing::hide_identity_of(&[&incoming, &existing]);

    let state = make_state(&engine);
    let events = ConflictResponderSink::new(&state, ConflictResolution::Overwrite, false);
    let result = move_files_with_progress_inner(
        &events,
        "op-unknown-move-overwrite",
        &state,
        std::slice::from_ref(&incoming),
        &folder,
        &WriteOperationConfig::default(),
    );

    assert!(
        matches!(result, Err(WriteOperationError::CantTellIfSameFile { ref path }) if *path == existing.display().to_string()),
        "got {result:?}"
    );
    assert_eq!(fs::read(&incoming).unwrap(), b"a different photo", "the source stays");
    assert_eq!(fs::read(&existing).unwrap(), b"the one already there");
}

/// ❗ Move, a folder onto a folder of its name: folders merge without a question,
/// so the move refuses up front, before anything moves or anyone is asked.
#[test]
fn a_move_of_a_folder_onto_one_it_cant_tell_from_it_refuses_before_merging() {
    let engine = TestOperations::new();
    let tmp = TestDir::new(&format!("unknown_identity_move_folder_{}", uuid::Uuid::new_v4()));
    let incoming = tmp.join("elsewhere").join("docs");
    let existing = tmp.join("folder").join("docs");
    fs::create_dir_all(&incoming).unwrap();
    fs::create_dir_all(&existing).unwrap();
    fs::write(incoming.join("new.txt"), b"new").unwrap();
    fs::write(existing.join("old.txt"), b"old").unwrap();
    let _unknown = cmdr_fs::testing::hide_identity_of(&[&incoming, &existing]);

    let state = make_state(&engine);
    let events = ConflictResponderSink::new(&state, ConflictResolution::Overwrite, true);
    let result = move_files_with_progress_inner(
        &events,
        "op-unknown-move-folder",
        &state,
        std::slice::from_ref(&incoming),
        &tmp.join("folder"),
        &WriteOperationConfig::default(),
    );

    assert!(
        matches!(result, Err(WriteOperationError::CantTellIfSameFile { ref path }) if *path == existing.display().to_string()),
        "got {result:?}"
    );
    assert!(events.inner.conflicts.lock_ignore_poison().is_empty());
    assert_eq!(dir_children(&incoming), vec!["new.txt"], "nothing moved");
    assert_eq!(dir_children(&existing), vec!["old.txt"]);
}

/// ❗ A same-volume folder merge (the folders tell apart fine) meeting a child it
/// can't tell from its own: that child's Overwrite refuses too.
#[test]
fn a_merged_child_it_cant_tell_from_its_source_refuses_an_overwrite() {
    let engine = TestOperations::new();
    let tmp = TestDir::new(&format!("unknown_identity_merge_child_{}", uuid::Uuid::new_v4()));
    let incoming = tmp.join("elsewhere").join("docs");
    let existing = tmp.join("folder").join("docs");
    fs::create_dir_all(&incoming).unwrap();
    fs::create_dir_all(&existing).unwrap();
    fs::write(incoming.join("notes.txt"), b"NEW").unwrap();
    fs::write(existing.join("notes.txt"), b"OLD").unwrap();
    let _unknown = cmdr_fs::testing::hide_identity_of(&[&incoming.join("notes.txt"), &existing.join("notes.txt")]);

    let state = make_state(&engine);
    let events = ConflictResponderSink::new(&state, ConflictResolution::Overwrite, false);
    let result = move_files_with_progress_inner(
        &events,
        "op-unknown-merge-child",
        &state,
        std::slice::from_ref(&incoming),
        &tmp.join("folder"),
        &WriteOperationConfig::default(),
    );

    assert!(
        matches!(result, Err(WriteOperationError::CantTellIfSameFile { .. })),
        "got {result:?}"
    );
    assert_eq!(
        fs::read(incoming.join("notes.txt")).unwrap(),
        b"NEW",
        "the source stays"
    );
    assert_eq!(fs::read(existing.join("notes.txt")).unwrap(), b"OLD");
}
