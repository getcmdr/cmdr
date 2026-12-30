//! A copied LINK meeting an existing entry on a destination that can't hold links
//! (a share or file system with no link operation, Windows today).
//!
//! The link is made under a `.cmdr-tmp-*` sibling and renamed over the
//! destination, so a refusal to make it leaves the person's file exactly as it
//! was. These cells arm the scope's `refuse_links` seam with the refusal those
//! drives give (or an ambiguous `EPERM`) and check the bytes that were there.

use super::super::conflict_responder_test_support::ConflictResponderSink;
use super::*;
use crate::event_sinks::CollectorEventSink;
use crate::testing::TestOperations;
use cmdr_fs::testing::TestDir;
use std::fs;

const USER_BYTES: &str = "THE PERSON'S OWN FILE";

fn temp(name: &str) -> TestDir {
    TestDir::new(&format!("copy_link_landing_{}_{}", name, uuid::Uuid::new_v4()))
}

/// A state whose links refuse as a drive with no link operation does.
fn refusing_state(engine: &TestOperations) -> Arc<WriteOperationState> {
    refusing_state_with(engine, || std::io::Error::from(std::io::ErrorKind::Unsupported))
}

fn refusing_state_with(engine: &TestOperations, error: fn() -> std::io::Error) -> Arc<WriteOperationState> {
    let state = Arc::new(engine.new_operation_state(Duration::from_millis(0)));
    state.scope().refuse_links(error);
    state
}

/// `src/note.txt` is a link; answers the source.
fn plant_source_link(root: &Path) -> PathBuf {
    let src = root.join("src");
    fs::create_dir_all(&src).unwrap();
    fs::write(root.join("target.txt"), "TARGET").unwrap();
    let link = src.join("note.txt");
    cmdr_fs::testing::symlink(root.join("target.txt"), &link).unwrap();
    link
}

/// Every name in `dir`, sorted, so a stray temp shows up.
fn names_in(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = cmdr_fs::dir_read::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[test]
fn an_overwrite_with_a_link_the_destination_refuses_keeps_the_file_that_was_there() {
    if cmdr_fs::testing::skip_without_symlinks() {
        return;
    }
    let engine = TestOperations::new();
    let dir = temp("file");
    let link = plant_source_link(&dir);
    let dst = dir.join("dst");
    fs::create_dir_all(&dst).unwrap();
    fs::write(dst.join("note.txt"), USER_BYTES).unwrap();

    let result = copy_files_with_progress_inner(
        &CollectorEventSink::new(),
        &OperationId::from_wire("op-link-refused-over-a-file"),
        &refusing_state(&engine),
        std::slice::from_ref(&link),
        &dst,
        &WriteOperationConfig {
            conflict_resolution: ConflictResolution::Overwrite,
            ..Default::default()
        },
    );

    let kept = dst.join("note.txt");
    assert!(!kept.is_symlink(), "the file stays a file");
    assert_eq!(
        fs::read_to_string(&kept).unwrap(),
        USER_BYTES,
        "the person's bytes survive"
    );
    assert_eq!(names_in(&dst), ["note.txt"], "no temp is left beside it");
    assert!(
        matches!(&result, Err(WriteOperationError::LinksNotSupported { path }) if *path == crate::wire_paths::engine_text(&dst.join("note.txt"))),
        "expected LinksNotSupported naming the destination, got {result:?}"
    );
}

/// `EPERM` is ambiguous (an immutable folder answers it as readily as Linux's
/// exFAT), so it stays a permission refusal, ❌ never "the drive can't hold
/// links". The person's file survives either way.
#[cfg(unix)]
#[test]
fn an_ambiguous_eperm_keeps_the_file_and_reads_as_a_permission_refusal() {
    let engine = TestOperations::new();
    let dir = temp("eperm");
    let link = plant_source_link(&dir);
    let dst = dir.join("dst");
    fs::create_dir_all(&dst).unwrap();
    fs::write(dst.join("note.txt"), USER_BYTES).unwrap();

    let result = copy_files_with_progress_inner(
        &CollectorEventSink::new(),
        &OperationId::from_wire("op-link-refused-eperm"),
        &refusing_state_with(&engine, || std::io::Error::from_raw_os_error(libc::EPERM)),
        std::slice::from_ref(&link),
        &dst,
        &WriteOperationConfig {
            conflict_resolution: ConflictResolution::Overwrite,
            ..Default::default()
        },
    );

    assert_eq!(
        fs::read_to_string(dst.join("note.txt")).unwrap(),
        USER_BYTES,
        "the person's bytes survive"
    );
    assert_eq!(names_in(&dst), ["note.txt"], "no temp is left beside it");
    assert!(
        matches!(&result, Err(WriteOperationError::PermissionDenied { path, .. }) if *path == crate::wire_paths::engine_text(&dst.join("note.txt"))),
        "expected a permission refusal naming the destination, got {result:?}"
    );
}

#[test]
fn a_new_link_the_destination_refuses_leaves_nothing_behind() {
    if cmdr_fs::testing::skip_without_symlinks() {
        return;
    }
    let engine = TestOperations::new();
    let dir = temp("fresh");
    let link = plant_source_link(&dir);
    let dst = dir.join("dst");
    fs::create_dir_all(&dst).unwrap();

    let result = copy_files_with_progress_inner(
        &CollectorEventSink::new(),
        &OperationId::from_wire("op-link-refused-fresh"),
        &refusing_state(&engine),
        std::slice::from_ref(&link),
        &dst,
        &WriteOperationConfig::default(),
    );

    assert!(
        matches!(result, Err(WriteOperationError::LinksNotSupported { .. })),
        "got {result:?}"
    );
    assert!(names_in(&dst).is_empty(), "nothing lands");
}

/// A refused link that was to be kept beside the file takes along the empty file that held its new
/// name. An `EPERM`, since a drive that holds no links is known before any name is picked.
#[cfg(unix)]
#[test]
fn a_refused_link_kept_beside_a_file_leaves_no_held_name() {
    let engine = TestOperations::new();
    let dir = temp("held");
    let link = plant_source_link(&dir);
    let dst = dir.join("dst");
    fs::create_dir_all(&dst).unwrap();
    fs::write(dst.join("note.txt"), USER_BYTES).unwrap();

    let result = copy_files_with_progress_inner(
        &CollectorEventSink::new(),
        &OperationId::from_wire("op-link-refused-kept-beside"),
        &refusing_state_with(&engine, || std::io::Error::from_raw_os_error(libc::EPERM)),
        std::slice::from_ref(&link),
        &dst,
        &WriteOperationConfig {
            conflict_resolution: ConflictResolution::Rename,
            ..Default::default()
        },
    );

    assert!(
        matches!(result, Err(WriteOperationError::PermissionDenied { .. })),
        "got {result:?}"
    );
    assert_eq!(names_in(&dst), ["note.txt"], "no empty `note (1).txt` is left");
}

/// A link meeting a FOLDER, Overwrite answered: the folder comes back whole.
#[test]
fn an_overwrite_of_a_folder_with_a_refused_link_puts_the_folder_back() {
    if cmdr_fs::testing::skip_without_symlinks() {
        return;
    }
    let engine = TestOperations::new();
    let dir = temp("folder");
    let link = plant_source_link(&dir);
    let dst = dir.join("dst");
    fs::create_dir_all(dst.join("note.txt")).unwrap();
    fs::write(dst.join("note.txt/inside.txt"), USER_BYTES).unwrap();
    let state = refusing_state(&engine);
    let events = ConflictResponderSink::new(&state, ConflictResolution::Overwrite, false);

    let result = copy_files_with_progress_inner(
        &events,
        &OperationId::from_wire("op-link-refused-over-a-folder"),
        &state,
        std::slice::from_ref(&link),
        &dst,
        &WriteOperationConfig {
            conflict_resolution: ConflictResolution::Stop,
            ..Default::default()
        },
    );

    assert!(
        matches!(result, Err(WriteOperationError::LinksNotSupported { .. })),
        "got {result:?}"
    );
    assert_eq!(
        fs::read_to_string(dst.join("note.txt/inside.txt")).unwrap(),
        USER_BYTES,
        "the folder and its file survive"
    );
    assert_eq!(names_in(&dst), ["note.txt"], "no aside is left beside it");
}

/// ❗ What another app puts at the name while the folder is set aside is never cleared for the link,
/// and neither is the link itself when its rename lost its answer. The folder goes beside it.
#[test]
fn what_took_a_folders_name_from_a_link_stays_and_the_folder_goes_beside_it() {
    if cmdr_fs::testing::skip_without_symlinks() {
        return;
    }
    for link_landed_unanswered in [false, true] {
        let engine = TestOperations::new();
        let dir = temp("folder-name-taken");
        let link = plant_source_link(&dir);
        let dst = dir.join("dst");
        let name = dst.join("note.txt");
        fs::create_dir_all(&name).unwrap();
        fs::write(name.join("inside.txt"), USER_BYTES).unwrap();
        let state = Arc::new(engine.new_operation_state(Duration::from_millis(0)));
        let landing_on = name.clone();
        state.scope().lost_answers().set(move |from, to| {
            let lands = to == landing_on && from.to_string_lossy().contains(cmdr_fs::staging::STAGING_TEMP_MARKER);
            if lands && !link_landed_unanswered {
                fs::write(to, "another app's").unwrap();
            }
            (lands && link_landed_unanswered).then_some(crate::unanswered_rename::lost::LostAnswer {
                happened: true,
                reads_as: cmdr_fs::os_error::OsErrorClass::TimedOut,
            })
        });
        let events = ConflictResponderSink::new(&state, ConflictResolution::Overwrite, false);

        let result = copy_files_with_progress_inner(
            &events,
            &OperationId::from_wire("op-link-over-a-folder-name-taken"),
            &state,
            std::slice::from_ref(&link),
            &dst,
            &WriteOperationConfig {
                conflict_resolution: ConflictResolution::Stop,
                ..Default::default()
            },
        );

        assert!(result.is_err(), "{link_landed_unanswered}");
        assert_eq!(names_in(&dst), ["note (recovered).txt", "note.txt"]);
        assert_eq!(
            fs::read_to_string(dst.join("note (recovered).txt/inside.txt")).unwrap(),
            USER_BYTES
        );
        if link_landed_unanswered {
            assert!(name.is_symlink(), "the link stays");
        } else {
            assert_eq!(fs::read_to_string(&name).unwrap(), "another app's");
        }
    }
}

/// The same Overwrite on a drive that holds links: the link replaces the file,
/// and the staging temp is gone.
#[test]
fn an_overwrite_with_a_link_lands_the_link_and_leaves_no_temp() {
    if cmdr_fs::testing::skip_without_symlinks() {
        return;
    }
    let engine = TestOperations::new();
    let dir = temp("lands");
    let link = plant_source_link(&dir);
    let dst = dir.join("dst");
    fs::create_dir_all(&dst).unwrap();
    fs::write(dst.join("note.txt"), USER_BYTES).unwrap();

    let result = copy_files_with_progress_inner(
        &CollectorEventSink::new(),
        &OperationId::from_wire("op-link-lands-over-a-file"),
        &Arc::new(engine.new_operation_state(Duration::from_millis(0))),
        std::slice::from_ref(&link),
        &dst,
        &WriteOperationConfig {
            conflict_resolution: ConflictResolution::Overwrite,
            ..Default::default()
        },
    );

    assert!(result.is_ok(), "got {result:?}");
    let landed = dst.join("note.txt");
    assert!(landed.is_symlink(), "the link replaced the file");
    assert_eq!(fs::read_link(&landed).unwrap(), dir.join("target.txt"));
    assert_eq!(names_in(&dst), ["note.txt"], "no temp is left beside it");
}

/// ❗ On a share the OS mounted, a link onto a free name can lose its answer like any landing. A copy
/// that carries on past failures stops there and names it, whether the server made it or not.
#[test]
fn a_new_link_nobody_answered_for_on_a_share_is_listed_as_not_sure() {
    use crate::unanswered_rename::lost::{LostAnswer, said_here};
    use cmdr_fs::os_error::OsErrorClass;
    if cmdr_fs::testing::skip_without_symlinks() {
        return;
    }
    let read_as = said_here([OsErrorClass::TimedOut, OsErrorClass::Io, OsErrorClass::Stale]);
    for (reads_as, happened) in read_as.into_iter().flat_map(|class| [(class, true), (class, false)]) {
        let what = format!("happened: {happened}, {reads_as:?}");
        let engine = TestOperations::new();
        let dir = temp("unanswered");
        let link = plant_source_link(&dir);
        let dst = dir.join("dst");
        fs::create_dir_all(&dst).unwrap();
        let _mount = crate::mounted_dates::played::PlayedMount::at(&dst);
        let state = Arc::new(engine.new_operation_state(Duration::ZERO).carrying_on());
        let place = dst.join("note.txt");
        let lands_on = place.clone();
        let loses = move |_: &Path, to: &Path| (to == lands_on).then_some(LostAnswer { happened, reads_as });
        state.scope().lost_answers().set(loses);

        copy_files_with_progress_inner(
            &CollectorEventSink::new(),
            &OperationId::from_wire("op-link-unanswered"),
            &state,
            std::slice::from_ref(&link),
            &dst,
            &WriteOperationConfig::default(),
        )
        .expect_err("nobody knows whether it landed, so the copy stops");

        assert_eq!(place.is_symlink(), happened, "{what}");
        let list = state.carry_on.not_transferred().expect("a list");
        assert_eq!(
            (list.files, list.items.len()),
            (0, 0),
            "it didn't fail, {what}: {list:?}"
        );
        let [unsure] = &list.not_sure[..] else {
            panic!("{what}: {list:?}");
        };
        assert_eq!(unsure.path, crate::wire_paths::engine_text(&link), "{what}");
        assert_eq!(unsure.place, crate::wire_paths::engine_text(&place), "{what}");
    }
}
