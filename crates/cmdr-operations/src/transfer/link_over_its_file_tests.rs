//! A link never overwrites what it leads to (#2436), through every local engine: a copy, a move on
//! one disk, and a staged move between two. `removal/replace.rs` holds the rule.
//!
//! Every cell starts as the report did: `laptop/Album` holds a link to something in
//! `backup/Album`, and the first `Album` goes to `backup` with Overwrite.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::{TestDir, skip_without_symlinks, symlink};
use cmdr_operation_log::types::{ExecutionStatus, Initiator, OpKind, OperationId, SkipReason};

use super::conflict_responder_test_support::ConflictResponderSink;
use super::copy::copy_files_with_progress_inner;
use super::move_op::move_files_with_progress_inner;
use super::move_op::test_support::run_local_move_engine;
use crate::event_sinks::CollectorEventSink;
use crate::journal;
use crate::named_leaf_undo_tests::UndoRig;
use crate::state::WriteOperationState;
use crate::testing::TestOperations;
use crate::types::{ConflictResolution, SkipCause, SkipReasonCount, WriteCompleteEvent, WriteOperationConfig};

const THE_ONLY_COPY: &[u8] = b"the only copy";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Engine {
    Copy,
    Move,
    /// As between two disks.
    StagedMove,
}

const ENGINES: [Engine; 3] = [Engine::Copy, Engine::Move, Engine::StagedMove];

/// Runs `engine` with every question answered `answer`, and answers how it completed.
fn run_under(
    engine: Engine,
    state: &Arc<WriteOperationState>,
    sources: &[PathBuf],
    into: &Path,
    (answer, for_all): (ConflictResolution, bool),
) -> WriteCompleteEvent {
    let events = ConflictResponderSink::new(state, answer, for_all);
    let config = WriteOperationConfig::default();
    match engine {
        Engine::Copy => copy_files_with_progress_inner(&events, "op-link", state, sources, into, &config),
        _ => {
            let staged = engine == Engine::StagedMove;
            run_local_move_engine(staged, &events, "op-link", state, sources, into, &config)
        }
    }
    .unwrap_or_else(|e| panic!("{engine:?}: {e:?}"));
    let complete = events.inner.complete.lock_ignore_poison();
    complete.first().expect("it completed").clone()
}

/// The two albums, the link not yet planted.
struct Albums {
    dir: TestDir,
}

impl Albums {
    fn new() -> Self {
        let dir = TestDir::new(&format!("link_over_its_file_{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(dir.join("laptop").join("Album")).unwrap();
        fs::create_dir_all(dir.join("backup").join("Album")).unwrap();
        Self { dir }
    }

    fn laptop(&self, name: &str) -> PathBuf {
        self.dir.join("laptop").join("Album").join(name)
    }

    fn backup(&self, name: &str) -> PathBuf {
        self.dir.join("backup").join("Album").join(name)
    }

    /// Copies or moves the laptop's album to the backup.
    fn send(
        &self,
        engine: Engine,
        answer: (ConflictResolution, bool),
    ) -> (WriteCompleteEvent, Arc<WriteOperationState>) {
        let operations = TestOperations::new();
        let state = Arc::new(operations.new_operation_state(Duration::ZERO));
        let album = self.dir.join("laptop").join("Album");
        let complete = run_under(engine, &state, &[album], &self.dir.join("backup"), answer);
        (complete, state)
    }
}

/// `backup/Album/<name>` as a link in `laptop/Album` spells it, relative.
fn relative_to_backup(name: &str) -> PathBuf {
    ["..", "..", "backup", "Album", name].iter().collect()
}

fn is_link(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|entry| entry.file_type().is_symlink())
}

const OVERWRITE: (ConflictResolution, bool) = (ConflictResolution::Overwrite, false);

fn assert_said(complete: &WriteCompleteEvent, state: &WriteOperationState, reason: SkipReason, what: &str) {
    assert_eq!(complete.files_skipped, 1, "{what}");
    assert_eq!(complete.skip_reasons, [SkipReasonCount { reason, count: 1 }], "{what}");
    let cause = match reason {
        SkipReason::LinkToDestination => SkipCause::LinkToDestination,
        _ => SkipCause::LinkUnverifiable,
    };
    let named = state.skips.snapshot();
    assert_eq!(named.items.len(), 1, "{what}: {named:?}");
    assert_eq!(named.items[0].reason, cause, "{what}");
}

/// The report's steps: one link to a file, full and relative, one answer or one for all. What
/// doesn't clash still goes, and a move leaves the link and its folder.
#[test]
fn a_link_to_the_file_it_would_replace_is_left_where_it_is() {
    if skip_without_symlinks() {
        return;
    }
    for engine in ENGINES {
        for relative in [false, true] {
            for for_all in [false, true] {
                let what = format!("{engine:?}, relative: {relative}, for all: {for_all}");
                let albums = Albums::new();
                let (link, file) = (albums.laptop("photo.jpg"), albums.backup("photo.jpg"));
                fs::write(&file, THE_ONLY_COPY).unwrap();
                fs::write(albums.laptop("other.jpg"), b"other").unwrap();
                let target = if relative {
                    relative_to_backup("photo.jpg")
                } else {
                    file.clone()
                };
                symlink(&target, &link).unwrap();

                let (complete, state) = albums.send(engine, (ConflictResolution::Overwrite, for_all));

                assert!(!is_link(&file), "{what}: the file is still a file");
                assert_eq!(fs::read(&file).unwrap(), THE_ONLY_COPY, "{what}");
                assert!(is_link(&link), "{what}: the link stays");
                assert_eq!(fs::read(&link).unwrap(), THE_ONLY_COPY, "{what}: and still works");
                assert_eq!(fs::read(albums.backup("other.jpg")).unwrap(), b"other", "{what}");
                assert_eq!(albums.laptop("other.jpg").exists(), engine == Engine::Copy, "{what}");
                assert_said(&complete, &state, SkipReason::LinkToDestination, &what);
                assert!(
                    state.skips.snapshot().items[0].path == crate::wire_paths::engine_text(&link),
                    "{what}: named where the person has it"
                );
            }
        }
    }
}

/// A link to a whole folder, to something in it, and to a folder around it, each meeting the real
/// folder, and a link to the folder around a file.
#[test]
fn a_link_into_or_around_what_it_would_replace_is_left_where_it_is() {
    if skip_without_symlinks() {
        return;
    }
    for engine in ENGINES {
        for leads_to in ["trip", "trip/day one", "trip/day one/photo.jpg", ".", ".."] {
            let what = format!("{engine:?}, to {leads_to}");
            let albums = Albums::new();
            let photo = albums.backup("trip").join("day one").join("photo.jpg");
            fs::create_dir_all(photo.parent().unwrap()).unwrap();
            fs::write(&photo, THE_ONLY_COPY).unwrap();
            let mut target = albums.dir.join("backup").join("Album");
            target.extend(leads_to.split('/').filter(|name| *name != "."));
            symlink(&target, albums.laptop("trip")).unwrap();

            let (complete, state) = albums.send(engine, OVERWRITE);

            assert_eq!(fs::read(&photo).unwrap(), THE_ONLY_COPY, "{what}");
            assert!(is_link(&albums.laptop("trip")), "{what}: the link stays");
            assert_said(&complete, &state, SkipReason::LinkToDestination, &what);
        }
    }
}

/// The way there may take several links, a linked folder, or the link that stands at the place.
#[test]
fn a_chain_of_links_to_what_the_first_would_replace_is_followed() {
    if skip_without_symlinks() {
        return;
    }
    for engine in ENGINES {
        // Through another link beside the album.
        let albums = Albums::new();
        let file = albums.backup("photo.jpg");
        fs::write(&file, THE_ONLY_COPY).unwrap();
        symlink(&file, albums.dir.join("shortcut")).unwrap();
        symlink(albums.dir.join("shortcut"), albums.laptop("photo.jpg")).unwrap();
        let (complete, state) = albums.send(engine, OVERWRITE);
        assert_eq!(fs::read(&file).unwrap(), THE_ONLY_COPY, "{engine:?}");
        assert_said(&complete, &state, SkipReason::LinkToDestination, "several links");

        // Through a link to the folder it's in.
        let albums = Albums::new();
        let file = albums.backup("photo.jpg");
        fs::write(&file, THE_ONLY_COPY).unwrap();
        symlink(albums.dir.join("backup"), albums.dir.join("drive")).unwrap();
        let through = albums.dir.join("drive").join("Album").join("photo.jpg");
        symlink(through, albums.laptop("photo.jpg")).unwrap();
        let (complete, state) = albums.send(engine, OVERWRITE);
        assert_eq!(fs::read(&file).unwrap(), THE_ONLY_COPY, "{engine:?}");
        assert_said(&complete, &state, SkipReason::LinkToDestination, "a linked folder");

        // Through the link that stands there: replaced, it would lead to itself.
        let albums = Albums::new();
        fs::write(albums.dir.join("real.jpg"), THE_ONLY_COPY).unwrap();
        symlink(albums.dir.join("real.jpg"), albums.backup("photo.jpg")).unwrap();
        symlink(albums.backup("photo.jpg"), albums.laptop("photo.jpg")).unwrap();
        let (complete, state) = albums.send(engine, OVERWRITE);
        assert_eq!(
            fs::read(albums.backup("photo.jpg")).unwrap(),
            THE_ONLY_COPY,
            "{engine:?}"
        );
        assert_said(
            &complete,
            &state,
            SkipReason::LinkToDestination,
            "the link that stands there",
        );
    }
}

/// Everything else is replaced when the person says so: a link to another file (one inside the
/// album that goes along, too), one whose target is gone, one in a loop, and one to the file the
/// link at the place leads to.
#[test]
fn a_link_that_leads_elsewhere_still_replaces() {
    if skip_without_symlinks() {
        return;
    }
    for engine in ENGINES {
        for case in [
            "another file",
            "a neighbor",
            "nothing",
            "a loop",
            "the same as the one there",
        ] {
            let what = format!("{engine:?}, to {case}");
            let albums = Albums::new();
            let place = albums.backup("photo.jpg");
            let elsewhere = albums.dir.join("elsewhere.jpg");
            fs::write(&elsewhere, b"elsewhere").unwrap();
            fs::write(albums.laptop("neighbor.jpg"), b"neighbor").unwrap();
            if case == "the same as the one there" {
                symlink(&elsewhere, &place).unwrap();
            } else {
                fs::write(&place, b"old").unwrap();
            }
            let target = match case {
                "a neighbor" => PathBuf::from("neighbor.jpg"),
                "nothing" => albums.dir.join("gone.jpg"),
                "a loop" => PathBuf::from("photo.jpg"),
                _ => elsewhere.clone(),
            };
            symlink(&target, albums.laptop("photo.jpg")).unwrap();

            let (complete, _) = albums.send(engine, OVERWRITE);

            assert!(is_link(&place), "{what}: the link stands there");
            assert_eq!(fs::read_link(&place).unwrap(), target, "{what}");
            assert_eq!(is_link(&albums.laptop("photo.jpg")), engine == Engine::Copy, "{what}");
            assert_eq!((complete.files_skipped, complete.skip_reasons), (0, vec![]), "{what}");
            assert_eq!(fs::read(&elsewhere).unwrap(), b"elsewhere", "{what}");
        }
    }
}

/// Two albums whose links cross: the first replaces, and the second then leads through it to the
/// file it would replace, so one real file is left.
#[test]
fn links_that_cross_leave_one_of_the_two_files() {
    if skip_without_symlinks() {
        return;
    }
    for engine in ENGINES {
        let albums = Albums::new();
        for (name, other) in [("a.jpg", "b.jpg"), ("b.jpg", "a.jpg")] {
            fs::write(albums.backup(name), THE_ONLY_COPY).unwrap();
            symlink(albums.backup(other), albums.laptop(name)).unwrap();
        }
        let (complete, _) = albums.send(engine, (ConflictResolution::Overwrite, true));
        assert_eq!(complete.files_skipped, 1, "{engine:?}");
        for name in ["a.jpg", "b.jpg"] {
            assert_eq!(
                fs::read(albums.backup(name)).unwrap(),
                THE_ONLY_COPY,
                "{engine:?}, {name}"
            );
        }
    }
}

/// The link itself selected, leading into the folder it would replace.
#[test]
fn a_selected_link_into_the_folder_it_would_replace_is_left_where_it_is() {
    if skip_without_symlinks() {
        return;
    }
    for engine in ENGINES {
        let albums = Albums::new();
        fs::create_dir_all(albums.backup("2026")).unwrap();
        fs::write(albums.backup("2026").join("photo.jpg"), THE_ONLY_COPY).unwrap();
        let link = albums.dir.join("desk").join("Album");
        fs::create_dir_all(link.parent().unwrap()).unwrap();
        symlink(albums.backup("2026"), &link).unwrap();

        let operations = TestOperations::new();
        let state = Arc::new(operations.new_operation_state(Duration::ZERO));
        let into = albums.dir.join("backup");
        let complete = run_under(engine, &state, std::slice::from_ref(&link), &into, OVERWRITE);

        let photo = albums.backup("2026").join("photo.jpg");
        assert_eq!(fs::read(photo).unwrap(), THE_ONLY_COPY, "{engine:?}");
        assert!(is_link(&link), "{engine:?}");
        assert_said(&complete, &state, SkipReason::LinkToDestination, &format!("{engine:?}"));
    }
}

/// A hard link to the file it would replace is that file: a move left it where it was and said it
/// moved.
#[test]
fn a_hard_link_to_the_file_it_would_replace_counts_as_a_skip() {
    for engine in ENGINES {
        let albums = Albums::new();
        fs::write(albums.backup("photo.jpg"), THE_ONLY_COPY).unwrap();
        fs::hard_link(albums.backup("photo.jpg"), albums.laptop("photo.jpg")).unwrap();
        let (complete, _) = albums.send(engine, OVERWRITE);
        assert_eq!(complete.files_skipped, 1, "{engine:?}");
        assert_eq!(
            complete.skip_reasons,
            [],
            "{engine:?}: it already exists, and that's all"
        );
        for photo in [albums.backup("photo.jpg"), albums.laptop("photo.jpg")] {
            assert_eq!(fs::read(photo).unwrap(), THE_ONLY_COPY, "{engine:?}");
        }
    }
}

/// Where the drive names no nodes, two paths may be one file.
#[test]
fn a_link_nobody_can_compare_keeps_both() {
    if skip_without_symlinks() {
        return;
    }
    for engine in ENGINES {
        let albums = Albums::new();
        let elsewhere = albums.dir.join("elsewhere.jpg");
        fs::write(&elsewhere, b"elsewhere").unwrap();
        fs::write(albums.backup("photo.jpg"), THE_ONLY_COPY).unwrap();
        symlink(&elsewhere, albums.laptop("photo.jpg")).unwrap();
        let _unknown = cmdr_fs::testing::hide_identity_of(&[&albums.backup("photo.jpg"), &elsewhere]);

        let (complete, state) = albums.send(engine, OVERWRITE);

        assert_eq!(
            fs::read(albums.backup("photo.jpg")).unwrap(),
            THE_ONLY_COPY,
            "{engine:?}"
        );
        assert!(is_link(&albums.laptop("photo.jpg")), "{engine:?}");
        assert_said(
            &complete,
            &state,
            SkipReason::UnverifiablePrecondition,
            &format!("{engine:?}"),
        );
    }
}

/// Undo takes back what went, and neither the file nor the link that stayed. A staged move that
/// skips anything can't be undone at all (`cross_fs_stop.rs::leave_staged_source`).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_undo_leaves_the_file_and_the_link_alone() {
    if skip_without_symlinks() {
        return;
    }
    for engine in [Engine::Copy, Engine::Move] {
        let rig = UndoRig::new();
        rig.vm.register("root", crate::host::testing::scratch_disk_root());
        let albums = Albums::new();
        fs::create_dir_all(albums.backup("2026")).unwrap();
        fs::write(albums.backup("2026").join("photo.jpg"), THE_ONLY_COPY).unwrap();
        let desk = albums.dir.join("desk");
        let (link, note) = (desk.join("Album"), desk.join("note.txt"));
        fs::create_dir_all(&desk).unwrap();
        symlink(albums.backup("2026"), &link).unwrap();
        fs::write(&note, b"note").unwrap();

        let kind = if engine == Engine::Copy {
            OpKind::Copy
        } else {
            OpKind::Move
        };
        let id = OperationId::from_wire("op-link");
        let state = Arc::new(rig.engine.new_operation_state(Duration::ZERO));
        journal::open_local_op(state.scope(), &id, kind, Initiator::User, 2, Some("root"));
        let into = albums.dir.join("backup");
        // The local engines wait for an answer on their own blocking thread.
        tokio::task::block_in_place(|| run_under(engine, &state, &[link.clone(), note.clone()], &into, OVERWRITE));
        journal::finalize_op_recorded(state.scope(), kind, ExecutionStatus::Done, &state.endings);
        assert!(into.join("note.txt").exists(), "{engine:?}: the note went");

        let report = rig.undo("op-link").await;

        assert_eq!(report.skipped, 0, "{engine:?}: {report:?}");
        assert!(!into.join("note.txt").exists(), "{engine:?}");
        assert_eq!(fs::read(&note).unwrap(), b"note", "{engine:?}");
        assert!(is_link(&link), "{engine:?}");
        let photo = albums.backup("2026").join("photo.jpg");
        assert_eq!(fs::read(photo).unwrap(), THE_ONLY_COPY, "{engine:?}");
    }
}

/// An answer that isn't Overwrite never asks where the link leads: Keep both lands it beside.
#[test]
fn keep_both_still_lands_the_link_beside_its_file() {
    if skip_without_symlinks() {
        return;
    }
    for engine in ENGINES {
        let albums = Albums::new();
        fs::write(albums.backup("photo.jpg"), THE_ONLY_COPY).unwrap();
        symlink(albums.backup("photo.jpg"), albums.laptop("photo.jpg")).unwrap();
        let (complete, _) = albums.send(engine, (ConflictResolution::Rename, false));
        assert_eq!(complete.files_skipped, 0, "{engine:?}");
        assert!(is_link(&albums.backup("photo (1).jpg")), "{engine:?}");
        assert_eq!(
            fs::read(albums.backup("photo.jpg")).unwrap(),
            THE_ONLY_COPY,
            "{engine:?}"
        );
    }
}

/// The way back: the file goes home, onto the link that was left there. The link leads to the very
/// file that arrives, so the two read as one, and replacing the link loses nothing.
#[test]
fn a_file_moved_back_over_the_link_left_in_its_place_replaces_it() {
    if skip_without_symlinks() {
        return;
    }
    for engine in [Engine::Move, Engine::StagedMove] {
        for in_a_folder in [true, false] {
            let what = format!("{engine:?}, in a folder: {in_a_folder}");
            let albums = Albums::new();
            let (home, away) = (albums.backup("photo.jpg"), albums.laptop("photo.jpg"));
            fs::write(&away, THE_ONLY_COPY).unwrap();
            symlink(&away, &home).unwrap();
            let complete = if in_a_folder {
                albums.send(engine, OVERWRITE).0
            } else {
                let operations = TestOperations::new();
                let state = Arc::new(operations.new_operation_state(Duration::ZERO));
                let into = albums.dir.join("backup").join("Album");
                run_under(engine, &state, std::slice::from_ref(&away), &into, OVERWRITE)
            };
            assert!(!is_link(&home), "{what}: the file is home");
            assert_eq!(fs::read(&home).unwrap(), THE_ONLY_COPY, "{what}");
            assert!(!away.exists(), "{what}");
            assert_eq!((complete.files_skipped, complete.skip_reasons), (0, vec![]), "{what}");
        }
    }
}

/// A copy of the file onto a link to it: the link goes, and there are two files.
#[test]
fn a_file_copied_over_a_link_to_it_replaces_the_link() {
    if skip_without_symlinks() {
        return;
    }
    let albums = Albums::new();
    let (file, link) = (albums.laptop("photo.jpg"), albums.backup("photo.jpg"));
    fs::write(&file, THE_ONLY_COPY).unwrap();
    symlink(&file, &link).unwrap();
    let (complete, _) = albums.send(Engine::Copy, OVERWRITE);
    assert!(!is_link(&link));
    for photo in [&file, &link] {
        assert_eq!(fs::read(photo).unwrap(), THE_ONLY_COPY);
    }
    assert_eq!((complete.files_skipped, complete.skip_reasons), (0, vec![]));
}

/// The whole local move of one picked item, every question answered Overwrite.
fn move_picked(source: &Path, into: &Path) -> (WriteCompleteEvent, Arc<WriteOperationState>) {
    let operations = TestOperations::new();
    let state = Arc::new(operations.new_operation_state(Duration::ZERO));
    let events = ConflictResponderSink::new(&state, ConflictResolution::Overwrite, false);
    let config = WriteOperationConfig::default();
    move_files_with_progress_inner(&events, "op-link", &state, &[source.to_path_buf()], into, &config).unwrap();
    let complete = events.inner.complete.lock_ignore_poison();
    (complete.first().expect("it completed").clone(), state)
}

/// A link and the file it leads to are two entries, so a link picked for a move onto its file isn't
/// "already there": it stays, and the person hears that, where they heard it had moved.
#[test]
fn a_link_picked_for_a_move_onto_its_file_is_never_called_moved() {
    if skip_without_symlinks() {
        return;
    }
    let albums = Albums::new();
    let (link, file) = (albums.laptop("photo.jpg"), albums.backup("photo.jpg"));
    fs::write(&file, THE_ONLY_COPY).unwrap();
    symlink(&file, &link).unwrap();
    let into = file.parent().unwrap();

    // The dry run finds the clash the move will ask about.
    let operations = TestOperations::new();
    let state = Arc::new(operations.new_operation_state(Duration::ZERO));
    let events = CollectorEventSink::new();
    let config = WriteOperationConfig {
        dry_run: true,
        ..WriteOperationConfig::default()
    };
    move_files_with_progress_inner(&events, "op-link", &state, std::slice::from_ref(&link), into, &config).unwrap();
    let found = events.dry_run.lock_ignore_poison();
    assert_eq!(found.first().expect("a dry run answers").conflicts_total, 1);

    let (complete, state) = move_picked(&link, into);
    assert!(is_link(&link) && !is_link(&file));
    assert_eq!(fs::read(&file).unwrap(), THE_ONLY_COPY);
    assert_said(&complete, &state, SkipReason::LinkToDestination, "the link");
}

/// The other way around: a picked file or folder goes home over the link left in its place, and a
/// link replaces another link to the same file.
#[test]
fn what_is_picked_for_a_move_over_a_link_to_it_replaces_the_link() {
    if skip_without_symlinks() {
        return;
    }
    let albums = Albums::new();
    let (link, file) = (albums.laptop("photo.jpg"), albums.backup("photo.jpg"));
    fs::write(&file, THE_ONLY_COPY).unwrap();
    symlink(&file, &link).unwrap();
    let (complete, _) = move_picked(&file, link.parent().unwrap());
    assert!(!is_link(&link) && !file.exists(), "the file is home");
    assert_eq!(fs::read(&link).unwrap(), THE_ONLY_COPY);
    assert_eq!((complete.files_processed, complete.files_skipped), (1, 0));

    let albums = Albums::new();
    fs::write(albums.backup("photo.jpg"), THE_ONLY_COPY).unwrap();
    let (away, home) = (
        albums.dir.join("backup").join("Album"),
        albums.dir.join("laptop").join("Album"),
    );
    fs::remove_dir(&home).unwrap();
    symlink(&away, &home).unwrap();
    let (complete, _) = move_picked(&away, home.parent().unwrap());
    assert!(!is_link(&home) && !away.exists(), "the folder is home");
    assert_eq!(fs::read(home.join("photo.jpg")).unwrap(), THE_ONLY_COPY);
    assert_eq!((complete.files_processed, complete.files_skipped), (1, 0));

    let albums = Albums::new();
    let real = albums.dir.join("real.jpg");
    fs::write(&real, THE_ONLY_COPY).unwrap();
    for link in [albums.laptop("photo.jpg"), albums.backup("photo.jpg")] {
        symlink(&real, link).unwrap();
    }
    let (complete, _) = move_picked(&albums.laptop("photo.jpg"), &albums.dir.join("backup").join("Album"));
    assert!(!is_link(&albums.laptop("photo.jpg")) && is_link(&albums.backup("photo.jpg")));
    assert_eq!((complete.files_processed, complete.files_skipped), (1, 0));
    assert_eq!(fs::read(&real).unwrap(), THE_ONLY_COPY);
}
