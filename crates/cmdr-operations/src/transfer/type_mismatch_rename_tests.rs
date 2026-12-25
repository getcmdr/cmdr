//! Integration tests for Rename conflict resolution on **type-mismatch**
//! clashes (folder source over a file dest, and file source over a folder
//! dest).
//!
//! **Data-safety contract pinned here.** cmdr's Rename semantics: keep the
//! EXISTING destination item untouched at its name, and land the INCOMING
//! item under a fresh `name (1)` name, with its full content. This is the
//! same rule file→file Rename follows (pinned by `conflict-copy.spec.ts`);
//! these tests pin it for the two type-mismatch directions, which had two
//! distinct bugs before:
//!
//! - **folder→file Rename was backwards**: the parent-creation branch in
//!   `copy_single_item` renamed the EXISTING file aside and created the
//!   incoming folder at the original name. Expected: existing file stays put,
//!   incoming folder lands at `name (1)`.
//! - **file→folder Rename lost the incoming bytes**: `find_unique_name`
//!   reserves the chosen name by creating a 0-byte placeholder (TOCTOU guard,
//!   commit `cd48abb8`). The regular-file copy then ran as
//!   if the name were free, which on the same-APFS-volume path goes
//!   through `copyfile(3)` with `COPYFILE_EXCL` — the placeholder is in the
//!   way, so the source bytes never land and `name (1)` stays 0 bytes.
//!
//! Both are driven end-to-end through `copy_files_with_progress_inner` with
//! `config.conflict_resolution = Rename`, which exercises the real
//! `resolve_conflict` → `apply_resolution` → copy path without needing the
//! Stop-mode oneshot channel.

use std::fs;
use std::sync::Arc;
use std::time::Duration;

use super::super::event_sinks::CollectorEventSink;
use super::super::host::OwnWrites;
use super::super::types::{ConflictResolution, WriteOperationConfig};
use super::copy::copy_files_with_progress_inner;
use super::move_op::move_files_with_progress_inner;
use crate::testing::TestOperations;
use cmdr_fs::testing::TestDir;

fn create_temp_dir(name: &str) -> TestDir {
    TestDir::new(&format!("type_mismatch_rename_{}_{}", name, uuid::Uuid::new_v4()))
}

fn rename_config() -> WriteOperationConfig {
    WriteOperationConfig {
        conflict_resolution: ConflictResolution::Rename,
        ..Default::default()
    }
}

/// Lists the child names of a directory, sorted. Fails the test if the path
/// isn't a readable directory.
fn dir_children(dir: &std::path::Path) -> Vec<String> {
    let mut names: Vec<String> = cmdr_fs::dir_read::read_dir(dir)
        .expect("dir should be readable")
        .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
        .collect();
    names.sort();
    names
}

/// Asserts no `.cmdr-temp-` aside or other stray artifact survived in `dir`
/// beyond the explicitly-expected names.
fn assert_no_temp_artifacts(dir: &std::path::Path) {
    for name in dir_children(dir) {
        assert!(
            !name.contains(".cmdr-temp-") && !name.contains(".cmdr-tmp-"),
            "stray temp artifact left behind: {name}"
        );
    }
}

// ============================================================================
// folder → file Rename
// ============================================================================

/// folder→file Rename: source is a folder, dest holds a file at the same name.
/// The existing file must stay put (still a file, original bytes); the incoming
/// folder lands at `name (1)` with its child.
///
/// Pre-fix this was BACKWARDS: the existing file got renamed to `thing (1)`
/// and the incoming folder landed at `thing`, clobbering the type the user
/// expected to keep.
#[test]
fn folder_over_file_rename_keeps_existing_file_lands_folder_renamed() {
    let engine = TestOperations::new();
    let temp_dir = create_temp_dir("folder_over_file");
    let src_root = temp_dir.join("src");
    let dst_root = temp_dir.join("dst");
    fs::create_dir_all(&dst_root).unwrap();

    // Source: a folder `thing/` with one child.
    fs::create_dir_all(src_root.join("thing")).unwrap();
    fs::write(src_root.join("thing/sentinel.txt"), "source-sentinel").unwrap();
    // Dest: a file `thing`.
    fs::write(dst_root.join("thing"), "dest-thing-bytes").unwrap();

    let events = CollectorEventSink::new();
    let state = Arc::new(engine.new_operation_state(Duration::from_millis(50)));
    let sources = vec![src_root.join("thing")];
    let config = rename_config();

    copy_files_with_progress_inner(&events, "op-folder-over-file", &state, &sources, &dst_root, &config)
        .expect("copy should succeed");

    // Existing dest file untouched at its name.
    let dest_file = dst_root.join("thing");
    assert!(
        fs::symlink_metadata(&dest_file).unwrap().is_file(),
        "existing dest `thing` must stay a file"
    );
    assert_eq!(
        fs::read_to_string(&dest_file).unwrap(),
        "dest-thing-bytes",
        "existing dest file bytes must be untouched"
    );

    // Incoming folder landed renamed, with its child intact.
    let renamed_dir = dst_root.join("thing (1)");
    assert!(
        fs::symlink_metadata(&renamed_dir).unwrap().is_dir(),
        "incoming folder must land at `thing (1)` as a directory"
    );
    assert_eq!(
        fs::read_to_string(renamed_dir.join("sentinel.txt")).unwrap(),
        "source-sentinel",
        "incoming folder's child must be copied with its content"
    );

    assert_eq!(
        dir_children(&dst_root),
        vec!["thing".to_string(), "thing (1)".to_string()]
    );
    assert_no_temp_artifacts(&dst_root);
}

// ============================================================================
// file → folder Rename
// ============================================================================

/// file→folder Rename: source is a file, dest holds a folder at the same name.
/// The existing folder must stay put (still a dir, original child intact); the
/// incoming file lands at `name (1)` with its REAL bytes (not 0).
///
/// Pre-fix the dest folder correctly survived, but `name (1)` was the 0-byte
/// `find_unique_name` placeholder — the source bytes were lost.
#[test]
fn file_over_folder_rename_keeps_existing_folder_lands_file_with_bytes() {
    let engine = TestOperations::new();
    let temp_dir = create_temp_dir("file_over_folder");
    let src_root = temp_dir.join("src");
    let dst_root = temp_dir.join("dst");
    fs::create_dir_all(&src_root).unwrap();
    fs::create_dir_all(&dst_root).unwrap();

    // Source: a file `item` with real bytes.
    let source_bytes = "source-item-real-bytes-not-empty";
    fs::write(src_root.join("item"), source_bytes).unwrap();
    // Dest: a folder `item/` with one child.
    fs::create_dir_all(dst_root.join("item")).unwrap();
    fs::write(dst_root.join("item/inside.txt"), "dest-inside").unwrap();

    let events = CollectorEventSink::new();
    let state = Arc::new(engine.new_operation_state(Duration::from_millis(50)));
    let sources = vec![src_root.join("item")];
    let config = rename_config();

    copy_files_with_progress_inner(&events, "op-file-over-folder", &state, &sources, &dst_root, &config)
        .expect("copy should succeed");

    // Existing dest folder untouched.
    let dest_folder = dst_root.join("item");
    assert!(
        fs::symlink_metadata(&dest_folder).unwrap().is_dir(),
        "existing dest `item` must stay a directory"
    );
    assert_eq!(
        fs::read_to_string(dest_folder.join("inside.txt")).unwrap(),
        "dest-inside",
        "existing dest folder's child must be untouched"
    );

    // Incoming file landed renamed, with its REAL bytes (the lost-bytes bug).
    let renamed_file = dst_root.join("item (1)");
    assert!(
        fs::symlink_metadata(&renamed_file).unwrap().is_file(),
        "incoming file must land at `item (1)` as a file"
    );
    assert_eq!(
        fs::read_to_string(&renamed_file).unwrap(),
        source_bytes,
        "incoming file at `item (1)` must hold the source bytes, not be a 0-byte placeholder"
    );

    assert_eq!(
        dir_children(&dst_root),
        vec!["item".to_string(), "item (1)".to_string()]
    );
    assert_no_temp_artifacts(&dst_root);
}

// ============================================================================
// Uniqueness escalation (TOCTOU-guard regression check)
// ============================================================================

/// A pre-existing `name (1)` must force the incoming item to `name (2)`. This
/// proves the rename path still consults `find_unique_name` (which reserves
/// the name atomically), so the TOCTOU fix from commit `cd48abb8` isn't
/// regressed by making the copy land on the reserved placeholder.
#[test]
fn file_over_folder_rename_escalates_past_existing_numbered_name() {
    let engine = TestOperations::new();
    let temp_dir = create_temp_dir("file_over_folder_escalate");
    let src_root = temp_dir.join("src");
    let dst_root = temp_dir.join("dst");
    fs::create_dir_all(&src_root).unwrap();
    fs::create_dir_all(&dst_root).unwrap();

    let source_bytes = "source-escalate-bytes";
    fs::write(src_root.join("item"), source_bytes).unwrap();
    // Dest folder at `item` plus an occupied `item (1)`.
    fs::create_dir_all(dst_root.join("item")).unwrap();
    fs::write(dst_root.join("item/inside.txt"), "dest-inside").unwrap();
    fs::write(dst_root.join("item (1)"), "pre-existing-one").unwrap();

    let events = CollectorEventSink::new();
    let state = Arc::new(engine.new_operation_state(Duration::from_millis(50)));
    let sources = vec![src_root.join("item")];
    let config = rename_config();

    copy_files_with_progress_inner(&events, "op-escalate", &state, &sources, &dst_root, &config)
        .expect("copy should succeed");

    // The occupied `item (1)` is untouched.
    assert_eq!(
        fs::read_to_string(dst_root.join("item (1)")).unwrap(),
        "pre-existing-one"
    );
    // The dest folder survives.
    assert!(fs::symlink_metadata(dst_root.join("item")).unwrap().is_dir());
    // The incoming file escalated to `item (2)` with its real bytes.
    let escalated = dst_root.join("item (2)");
    assert!(fs::symlink_metadata(&escalated).unwrap().is_file());
    assert_eq!(fs::read_to_string(&escalated).unwrap(), source_bytes);

    assert_no_temp_artifacts(&dst_root);
}

/// folder→file Rename with a pre-existing numbered name escalates too, and the
/// incoming folder's child still lands.
#[test]
fn folder_over_file_rename_escalates_past_existing_numbered_name() {
    let engine = TestOperations::new();
    let temp_dir = create_temp_dir("folder_over_file_escalate");
    let src_root = temp_dir.join("src");
    let dst_root = temp_dir.join("dst");
    fs::create_dir_all(&dst_root).unwrap();

    fs::create_dir_all(src_root.join("thing")).unwrap();
    fs::write(src_root.join("thing/sentinel.txt"), "source-sentinel").unwrap();
    fs::write(dst_root.join("thing"), "dest-thing").unwrap();
    fs::write(dst_root.join("thing (1)"), "pre-existing-one").unwrap();

    let events = CollectorEventSink::new();
    let state = Arc::new(engine.new_operation_state(Duration::from_millis(50)));
    let sources = vec![src_root.join("thing")];
    let config = rename_config();

    copy_files_with_progress_inner(&events, "op-folder-escalate", &state, &sources, &dst_root, &config)
        .expect("copy should succeed");

    assert_eq!(fs::read_to_string(dst_root.join("thing")).unwrap(), "dest-thing");
    assert_eq!(
        fs::read_to_string(dst_root.join("thing (1)")).unwrap(),
        "pre-existing-one"
    );
    let escalated = dst_root.join("thing (2)");
    assert!(fs::symlink_metadata(&escalated).unwrap().is_dir());
    assert_eq!(
        fs::read_to_string(escalated.join("sentinel.txt")).unwrap(),
        "source-sentinel"
    );

    assert_no_temp_artifacts(&dst_root);
}

// ============================================================================
// Move path (same-FS rename) — mirrors the copy cases above
// ============================================================================

/// folder→file Rename on the same-FS move path: existing file kept, incoming
/// folder lands at `name (1)`. The move path had the same backwards/overwrite
/// hazard as copy once Rename's name was held by a file
/// (`Onto::HeldName`); this pins the corrected `move_resolved_into_place`.
#[test]
fn move_folder_over_file_rename_keeps_existing_file_lands_folder_renamed() {
    let engine = TestOperations::new();
    let temp_dir = create_temp_dir("move_folder_over_file");
    let src_root = temp_dir.join("src");
    let dst_root = temp_dir.join("dst");
    fs::create_dir_all(&dst_root).unwrap();

    fs::create_dir_all(src_root.join("thing")).unwrap();
    fs::write(src_root.join("thing/sentinel.txt"), "source-sentinel").unwrap();
    fs::write(dst_root.join("thing"), "dest-thing-bytes").unwrap();

    let events = CollectorEventSink::new();
    let state = Arc::new(engine.new_operation_state(Duration::from_millis(50)));
    let sources = vec![src_root.join("thing")];
    let config = rename_config();

    move_files_with_progress_inner(&events, "mv-folder-over-file", &state, &sources, &dst_root, &config)
        .expect("move should succeed");

    let dest_file = dst_root.join("thing");
    assert!(fs::symlink_metadata(&dest_file).unwrap().is_file(), "dest file kept");
    assert_eq!(fs::read_to_string(&dest_file).unwrap(), "dest-thing-bytes");

    let renamed_dir = dst_root.join("thing (1)");
    assert!(
        fs::symlink_metadata(&renamed_dir).unwrap().is_dir(),
        "folder landed renamed"
    );
    assert_eq!(
        fs::read_to_string(renamed_dir.join("sentinel.txt")).unwrap(),
        "source-sentinel"
    );
    // Move consumed the source.
    assert!(!src_root.join("thing").exists(), "source folder moved away");
    assert_no_temp_artifacts(&dst_root);
}

/// file→folder Rename on the same-FS move path: existing folder kept, incoming
/// file lands at `name (1)` with its real bytes (placeholder consumed).
#[test]
fn move_file_over_folder_rename_keeps_existing_folder_lands_file() {
    let engine = TestOperations::new();
    let temp_dir = create_temp_dir("move_file_over_folder");
    let src_root = temp_dir.join("src");
    let dst_root = temp_dir.join("dst");
    fs::create_dir_all(&src_root).unwrap();
    fs::create_dir_all(&dst_root).unwrap();

    let source_bytes = "source-item-real-bytes";
    fs::write(src_root.join("item"), source_bytes).unwrap();
    fs::create_dir_all(dst_root.join("item")).unwrap();
    fs::write(dst_root.join("item/inside.txt"), "dest-inside").unwrap();

    let events = CollectorEventSink::new();
    let state = Arc::new(engine.new_operation_state(Duration::from_millis(50)));
    let sources = vec![src_root.join("item")];
    let config = rename_config();

    move_files_with_progress_inner(&events, "mv-file-over-folder", &state, &sources, &dst_root, &config)
        .expect("move should succeed");

    let dest_folder = dst_root.join("item");
    assert!(fs::symlink_metadata(&dest_folder).unwrap().is_dir(), "dest folder kept");
    assert_eq!(
        fs::read_to_string(dest_folder.join("inside.txt")).unwrap(),
        "dest-inside"
    );

    let renamed_file = dst_root.join("item (1)");
    assert!(
        fs::symlink_metadata(&renamed_file).unwrap().is_file(),
        "file landed renamed"
    );
    assert_eq!(
        fs::read_to_string(&renamed_file).unwrap(),
        source_bytes,
        "moved file must hold its real bytes"
    );
    assert!(!src_root.join("item").exists(), "source file moved away");
    assert_no_temp_artifacts(&dst_root);
}

// ============================================================================
// The held name, once somebody else is at it
// ============================================================================

/// Another app that saves into the empty file holding a name, between Cmdr making it and
/// Cmdr landing there: at the next announce of that name.
struct SavesInto(std::path::PathBuf);

impl OwnWrites for SavesInto {
    fn announce(&self, path: &std::path::Path) {
        if path == self.0 && fs::symlink_metadata(path).is_ok_and(|held| held.is_file() && held.len() == 0) {
            fs::write(path, "theirs").expect("the other app saves");
        }
    }
}

/// ❗ A folder can't land on the file that holds its new name, so that file goes first. Not when
/// somebody saved into it: then it stays, and so does everything the folder holds.
#[test]
fn a_held_name_somebody_saved_into_is_never_cleared_for_a_folder() {
    for moves in [false, true] {
        let temp_dir = create_temp_dir("saved_into_the_held_name");
        let (src_root, dst_root) = (temp_dir.join("src"), temp_dir.join("dst"));
        fs::create_dir_all(src_root.join("thing")).unwrap();
        fs::create_dir_all(&dst_root).unwrap();
        fs::write(src_root.join("thing/sentinel.txt"), "source-sentinel").unwrap();
        fs::write(dst_root.join("thing"), "dest-thing-bytes").unwrap();

        let held = dst_root.join("thing (1)");
        let engine = TestOperations::with(|builder| builder.own_writes(Arc::new(SavesInto(held.clone()))));
        let events = CollectorEventSink::new();
        let state = Arc::new(engine.new_operation_state(Duration::from_millis(50)));
        let sources = vec![src_root.join("thing")];
        let run = if moves {
            move_files_with_progress_inner
        } else {
            copy_files_with_progress_inner
        };

        let ended = run(&events, "op-saved-into", &state, &sources, &dst_root, &rename_config());

        let what = format!("moves: {moves}, ended: {ended:?}");
        assert!(ended.is_err(), "{what}");
        assert_eq!(fs::read_to_string(&held).ok().as_deref(), Some("theirs"), "{what}");
        assert_eq!(
            fs::read_to_string(dst_root.join("thing")).unwrap(),
            "dest-thing-bytes",
            "{what}"
        );
        assert_eq!(
            fs::read_to_string(src_root.join("thing/sentinel.txt")).unwrap(),
            "source-sentinel",
            "{what}"
        );
        assert_no_temp_artifacts(&dst_root);
    }
}

/// The same for a file that moves: it lands on the held name only while that's Cmdr's.
#[test]
fn a_held_name_somebody_saved_into_is_never_moved_over() {
    let temp_dir = create_temp_dir("saved_into_before_a_move");
    let (src_root, dst_root) = (temp_dir.join("src"), temp_dir.join("dst"));
    fs::create_dir_all(&src_root).unwrap();
    fs::create_dir_all(&dst_root).unwrap();
    fs::write(src_root.join("notes.txt"), "mine").unwrap();
    fs::write(dst_root.join("notes.txt"), "old").unwrap();

    let held = dst_root.join("notes (1).txt");
    let engine = TestOperations::with(|builder| builder.own_writes(Arc::new(SavesInto(held.clone()))));
    let events = CollectorEventSink::new();
    let state = Arc::new(engine.new_operation_state(Duration::from_millis(50)));
    let sources = vec![src_root.join("notes.txt")];
    let ended = move_files_with_progress_inner(&events, "mv-saved-into", &state, &sources, &dst_root, &rename_config());

    assert!(ended.is_err(), "{ended:?}");
    assert_eq!(fs::read_to_string(&held).unwrap(), "theirs", "{ended:?}");
    assert_eq!(fs::read_to_string(dst_root.join("notes.txt")).unwrap(), "old");
    assert_eq!(fs::read_to_string(src_root.join("notes.txt")).unwrap(), "mine");
}

/// ❗ And for what a copy lands there, a file or a link: the copy itself takes as long as the file
/// is big, and what somebody saved at the name meanwhile stays, with nothing of Cmdr's beside it.
#[test]
fn a_held_name_somebody_saved_into_is_never_copied_over() {
    use cmdr_fs::testing::{skip_without_symlinks, symlink};
    for link in [false, true] {
        if link && skip_without_symlinks() {
            continue;
        }
        let temp_dir = create_temp_dir("saved_into_during_a_copy");
        let (src_root, dst_root) = (temp_dir.join("src"), temp_dir.join("dst"));
        fs::create_dir_all(&src_root).unwrap();
        fs::create_dir_all(&dst_root).unwrap();
        match link {
            true => symlink("nowhere", src_root.join("notes.txt")).unwrap(),
            false => fs::write(src_root.join("notes.txt"), "mine").unwrap(),
        }
        fs::write(dst_root.join("notes.txt"), "old").unwrap();

        let held = dst_root.join("notes (1).txt");
        let engine = TestOperations::with(|builder| builder.own_writes(Arc::new(SavesInto(held.clone()))));
        let events = CollectorEventSink::new();
        let state = Arc::new(engine.new_operation_state(Duration::from_millis(50)));
        let sources = vec![src_root.join("notes.txt")];
        let ended =
            copy_files_with_progress_inner(&events, "cp-saved-into", &state, &sources, &dst_root, &rename_config());

        let what = format!("link: {link}, ended: {ended:?}");
        assert_eq!(fs::read_to_string(&held).ok().as_deref(), Some("theirs"), "{what}");
        assert!(ended.is_err(), "{what}");
        assert_eq!(fs::read_to_string(dst_root.join("notes.txt")).unwrap(), "old", "{what}");
        assert_eq!(dir_children(&dst_root), ["notes (1).txt", "notes.txt"], "{what}");
    }
}

/// The other side of it: a copy that stops before its file landed takes the empty file that held
/// the name with it.
#[test]
fn a_copy_that_fails_leaves_no_held_name_behind() {
    let temp_dir = create_temp_dir("held_name_after_a_failure");
    let (src_root, dst_root) = (temp_dir.join("src"), temp_dir.join("dst"));
    fs::create_dir_all(&src_root).unwrap();
    fs::create_dir_all(&dst_root).unwrap();
    fs::write(src_root.join("notes.txt"), "mine").unwrap();
    fs::write(dst_root.join("notes.txt"), "old").unwrap();

    /// The source goes the moment the name is held.
    struct SourceGoes {
        source: std::path::PathBuf,
        held: std::path::PathBuf,
    }
    impl OwnWrites for SourceGoes {
        fn announce(&self, path: &std::path::Path) {
            if path == self.held && self.held.exists() {
                let _ = fs::remove_file(&self.source);
            }
        }
    }
    let goes = SourceGoes {
        source: src_root.join("notes.txt"),
        held: dst_root.join("notes (1).txt"),
    };
    let engine = TestOperations::with(|builder| builder.own_writes(Arc::new(goes)));
    let events = CollectorEventSink::new();
    let state = Arc::new(engine.new_operation_state(Duration::from_millis(50)));
    let sources = vec![src_root.join("notes.txt")];
    let ended = copy_files_with_progress_inner(&events, "cp-fails", &state, &sources, &dst_root, &rename_config());

    assert!(ended.is_err(), "{ended:?}");
    assert_eq!(dir_children(&dst_root), ["notes.txt"], "{ended:?}");
}

/// So does one canceled between the pick and the copy.
#[test]
fn a_copy_canceled_right_after_the_pick_leaves_no_held_name_behind() {
    let temp_dir = create_temp_dir("held_name_after_a_cancel");
    let (src_root, dst_root) = (temp_dir.join("src"), temp_dir.join("dst"));
    fs::create_dir_all(&src_root).unwrap();
    fs::create_dir_all(&dst_root).unwrap();
    fs::write(src_root.join("notes.txt"), "mine").unwrap();
    fs::write(dst_root.join("notes.txt"), "old").unwrap();

    /// The person presses Cancel as the name is picked.
    #[derive(Default)]
    struct CancelsAtThePick {
        held: std::path::PathBuf,
        state: std::sync::OnceLock<Arc<crate::state::WriteOperationState>>,
    }
    impl OwnWrites for CancelsAtThePick {
        fn announce(&self, path: &std::path::Path) {
            if path == self.held
                && let Some(state) = self.state.get()
            {
                state.intent().set_for_test(crate::state::OperationIntent::Stopped);
            }
        }
    }
    let cancels = Arc::new(CancelsAtThePick {
        held: dst_root.join("notes (1).txt"),
        ..CancelsAtThePick::default()
    });
    let engine = TestOperations::with(|builder| builder.own_writes(Arc::clone(&cancels) as _));
    let events = CollectorEventSink::new();
    let state = Arc::new(engine.new_operation_state(Duration::from_millis(50)));
    assert!(cancels.state.set(Arc::clone(&state)).is_ok());
    let sources = vec![src_root.join("notes.txt")];
    let ended = copy_files_with_progress_inner(&events, "cp-canceled", &state, &sources, &dst_root, &rename_config());

    assert!(
        matches!(ended, Err(crate::types::WriteOperationError::Cancelled { .. })),
        "{ended:?}"
    );
    assert_eq!(dir_children(&dst_root), ["notes.txt"], "{ended:?}");
}

/// ❗ A folder that refused the empty file has nothing of Cmdr's at the name, so an empty file that
/// turns up there is somebody else's, and stays.
#[cfg(unix)]
#[test]
fn an_empty_file_at_a_name_nothing_held_stays() {
    use std::os::unix::fs::PermissionsExt as _;
    for moves in [false, true] {
        let temp_dir = create_temp_dir("a_name_nothing_held");
        let (src_root, dst_root) = (temp_dir.join("src"), temp_dir.join("dst"));
        fs::create_dir_all(&src_root).unwrap();
        fs::create_dir_all(&dst_root).unwrap();
        fs::write(src_root.join("notes.txt"), "mine").unwrap();
        fs::write(dst_root.join("notes.txt"), "old").unwrap();

        /// The folder takes nothing while the name is picked. By the landing it does, and somebody
        /// made an empty file there.
        struct RefusesThePick {
            held: std::path::PathBuf,
            picked: std::sync::atomic::AtomicBool,
        }
        impl OwnWrites for RefusesThePick {
            fn announce(&self, path: &std::path::Path) {
                if path != self.held {
                    return;
                }
                let folder = path.parent().expect("a folder");
                let lands = self.picked.swap(true, std::sync::atomic::Ordering::SeqCst);
                let mode = if lands { 0o755 } else { 0o555 };
                fs::set_permissions(folder, fs::Permissions::from_mode(mode)).expect("the folder's own mode");
                if lands {
                    fs::write(path, "").expect("somebody makes an empty file");
                }
            }
        }
        let held = dst_root.join("notes (1).txt");
        let refuses = RefusesThePick {
            held: held.clone(),
            picked: false.into(),
        };
        let engine = TestOperations::with(|builder| builder.own_writes(Arc::new(refuses)));
        let events = CollectorEventSink::new();
        let state = Arc::new(engine.new_operation_state(Duration::from_millis(50)));
        let sources = vec![src_root.join("notes.txt")];
        let run = if moves {
            move_files_with_progress_inner
        } else {
            copy_files_with_progress_inner
        };
        let ended = run(
            &events,
            "op-nothing-held",
            &state,
            &sources,
            &dst_root,
            &rename_config(),
        );

        let what = format!("moves: {moves}, ended: {ended:?}");
        assert!(ended.is_err(), "{what}");
        assert_eq!(fs::read_to_string(&held).ok().as_deref(), Some(""), "{what}");
        assert_eq!(
            fs::read_to_string(src_root.join("notes.txt")).unwrap(),
            "mine",
            "{what}"
        );
    }
}
