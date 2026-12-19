//! `plan_reversibility`'s cells: the note's per-kind table
//! (`docs/notes/agent-access/rollbackable-before-start.md`), first as the pure
//! verdict over a collision shape, then end to end over real volumes.
//! `super::` here is `reversibility`.

use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::deadline::Deadline;
use cmdr_fs::testing::WedgedVolume;
use cmdr_fs::volume::{InMemoryVolume, ScanConflict, Volume};
use cmdr_operation_log::types::NotRollbackableReason;

use super::{PlannedWrite, Reversibility, ReversibilityQuery, ReversibilityUnknown, TransferShape, verdict_for};
use crate::testing::TestOperations;
use crate::types::ConflictResolution;

const BUDGET: Duration = Duration::from_secs(5);

fn collision(source_is_directory: bool, dest_is_directory: bool) -> ScanConflict {
    ScanConflict {
        source_path: "/src/item".into(),
        dest_path: "/dest/item".into(),
        source_size: 1,
        dest_size: 1,
        source_modified: None,
        dest_modified: None,
        source_is_directory,
        dest_is_directory,
    }
}

const NOT: fn(NotRollbackableReason) -> Reversibility = Reversibility::Not;
const FULLY: Reversibility = Reversibility::FullyRollbackable;

// ============================================================================
// The verdict, per shape, policy, and collision
// ============================================================================

#[test]
fn nothing_colliding_is_rollbackable_on_every_shape_and_policy() {
    for shape in [
        TransferShape::Copy,
        TransferShape::MoveRenaming,
        TransferShape::MoveStaged,
        TransferShape::MoveCrossVolume,
    ] {
        for policy in [
            ConflictResolution::Skip,
            ConflictResolution::Rename,
            ConflictResolution::Overwrite,
            ConflictResolution::Stop,
        ] {
            assert_eq!(verdict_for(shape, policy, &[]), FULLY, "{shape:?} {policy:?}");
        }
    }
}

#[test]
fn a_copy_that_skips_or_keeps_both_stays_rollbackable_through_any_collision() {
    let clashes = [collision(false, false), collision(true, true), collision(true, false)];
    for policy in [ConflictResolution::Skip, ConflictResolution::Rename] {
        for shape in [TransferShape::Copy, TransferShape::MoveCrossVolume] {
            assert_eq!(verdict_for(shape, policy, &clashes), FULLY, "{shape:?} {policy:?}");
        }
    }
}

#[test]
fn a_policy_that_may_replace_a_file_is_not_rollbackable_once_anything_collides() {
    // `Stop` counts: the person it asks may answer Overwrite.
    for policy in [
        ConflictResolution::Overwrite,
        ConflictResolution::OverwriteSmaller,
        ConflictResolution::OverwriteOlder,
        ConflictResolution::Stop,
    ] {
        for shape in [
            TransferShape::Copy,
            TransferShape::MoveCrossVolume,
            TransferShape::MoveRenaming,
        ] {
            assert_eq!(
                verdict_for(shape, policy, &[collision(false, false)]),
                NOT(NotRollbackableReason::Overwrote),
                "{shape:?} {policy:?}"
            );
        }
    }
}

#[test]
fn a_renaming_move_onto_a_same_named_folder_merges_whatever_the_policy() {
    for policy in [
        ConflictResolution::Skip,
        ConflictResolution::Rename,
        ConflictResolution::Overwrite,
    ] {
        assert_eq!(
            verdict_for(TransferShape::MoveRenaming, policy, &[collision(true, true)]),
            NOT(NotRollbackableReason::DirectoryMerge),
            "{policy:?}"
        );
    }
}

#[test]
fn a_renaming_move_whose_files_clash_under_skip_or_keep_both_stays_rollbackable() {
    let clashes = [collision(false, false), collision(true, false), collision(false, true)];
    for policy in [ConflictResolution::Skip, ConflictResolution::Rename] {
        assert_eq!(
            verdict_for(TransferShape::MoveRenaming, policy, &clashes),
            FULLY,
            "{policy:?}"
        );
    }
}

#[test]
fn a_staged_move_is_void_on_any_collision_skip_included() {
    for policy in [ConflictResolution::Skip, ConflictResolution::Rename] {
        assert_eq!(
            verdict_for(TransferShape::MoveStaged, policy, &[collision(false, false)]),
            NOT(NotRollbackableReason::StagedConflictResolved),
            "{policy:?}"
        );
    }
    assert_eq!(
        verdict_for(
            TransferShape::MoveStaged,
            ConflictResolution::Skip,
            &[collision(true, true)]
        ),
        NOT(NotRollbackableReason::DirectoryMerge)
    );
}

// ============================================================================
// End to end, over real volumes
// ============================================================================

/// An engine with two in-memory volumes, `mem` and `other`, each holding
/// `/src/a.txt`, `/src/folder/`, `/dest/a.txt`, and `/dest/folder/`.
async fn rig() -> (TestOperations, Arc<InMemoryVolume>, Arc<InMemoryVolume>) {
    let engine = TestOperations::new();
    let mem = Arc::new(InMemoryVolume::new("Mem"));
    let other = Arc::new(InMemoryVolume::new("Other"));
    for volume in [&mem, &other] {
        for folder in ["/src", "/src/folder", "/dest", "/dest/folder", "/empty"] {
            volume.create_directory(&path(folder)).await.expect("a folder");
        }
        for file in ["/src/a.txt", "/src/b.txt", "/dest/a.txt"] {
            volume.create_file(&path(file), b"bytes").await.expect("a file");
        }
    }
    engine.volumes().register("mem", Arc::clone(&mem) as Arc<dyn Volume>);
    engine
        .volumes()
        .register("other", Arc::clone(&other) as Arc<dyn Volume>);
    (engine, mem, other)
}

fn path(text: &str) -> AppPathBuf {
    crate::testing::app_path_buf(text)
}

fn query(
    kind: PlannedWrite,
    sources: &[&str],
    destination: Option<(&str, &str)>,
    policy: ConflictResolution,
) -> ReversibilityQuery {
    ReversibilityQuery {
        kind,
        source_volume_id: "mem".into(),
        sources: sources.iter().map(|source| path(source)).collect(),
        destination: destination.map(|(volume, place)| (volume.to_string(), place.to_string())),
        policy,
    }
}

async fn verdict(engine: &TestOperations, query: ReversibilityQuery) -> Reversibility {
    engine.plan_reversibility_within(Deadline::new(BUDGET), query).await
}

#[tokio::test]
async fn a_tag_and_a_new_entry_in_a_plain_folder_are_rollbackable() {
    let (engine, _, _) = rig().await;
    let tag = query(PlannedWrite::Tag, &["/src/a.txt"], None, ConflictResolution::Skip);
    assert_eq!(verdict(&engine, tag).await, FULLY);
    for kind in [PlannedWrite::CreateFolder, PlannedWrite::CreateFile] {
        let create = query(kind, &[], Some(("mem", "/dest")), ConflictResolution::Skip);
        assert_eq!(verdict(&engine, create).await, FULLY, "{kind:?}");
    }
}

#[tokio::test]
async fn a_forced_rename_is_never_called_rollbackable() {
    // #2100: its journal row says rollbackable today; this verdict mustn't.
    let (engine, _, _) = rig().await;
    let forced = query(
        PlannedWrite::Rename { forced: true },
        &["/src/a.txt"],
        None,
        ConflictResolution::Skip,
    );
    assert_eq!(verdict(&engine, forced).await, NOT(NotRollbackableReason::Overwrote));
    let plain = query(
        PlannedWrite::Rename { forced: false },
        &["/src/a.txt"],
        None,
        ConflictResolution::Skip,
    );
    assert_eq!(verdict(&engine, plain).await, FULLY);
}

#[tokio::test]
async fn a_trash_on_a_volume_with_no_trash_wont_run_so_it_cant_say() {
    let (engine, mem, _) = rig().await;
    assert!(!mem.has_trash(), "the premise: an in-memory volume has no trash");
    let trash = query(PlannedWrite::Trash, &["/src/a.txt"], None, ConflictResolution::Skip);
    assert_eq!(
        verdict(&engine, trash).await,
        Reversibility::Unknown(ReversibilityUnknown::NoTrashHere)
    );
}

/// A local folder on this Mac's disk has a trash; whether undo can find what it
/// trashed is the platform's to say.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn a_trash_where_the_platform_reports_its_landing_is_rollbackable_and_linuxs_is_unknown() {
    let engine = TestOperations::new();
    let dir = tempfile::tempdir().expect("a scratch dir");
    std::fs::write(dir.path().join("a.txt"), b"bytes").expect("a file");
    let local = Arc::new(cmdr_local::LocalPosixVolume::local_folder(
        "Local",
        dir.path(),
        crate::host::testing::pane_order_host(),
    ));
    assert!(
        local.has_trash(),
        "the premise: a local folder on the Mac's disk has a trash"
    );
    engine.volumes().register("local", local as Arc<dyn Volume>);
    let trash = ReversibilityQuery {
        kind: PlannedWrite::Trash,
        source_volume_id: "local".into(),
        sources: vec![crate::testing::app_path_of(&dir.path().join("a.txt"))],
        destination: None,
        policy: ConflictResolution::Skip,
    };
    assert_eq!(engine.trash_verdict(&trash, true).await, FULLY);
    assert_eq!(
        engine.trash_verdict(&trash, false).await,
        Reversibility::Unknown(ReversibilityUnknown::TrashLocationUnreported),
        "Linux's XDG trash reports where an item landed only after it's trashed"
    );
}

#[tokio::test]
async fn a_compress_is_rollbackable_only_onto_a_free_name() {
    let (engine, mem, _) = rig().await;
    let fresh = query(
        PlannedWrite::Compress,
        &["/src/a.txt"],
        Some(("mem", "/dest/new.zip")),
        ConflictResolution::Skip,
    );
    assert_eq!(verdict(&engine, fresh).await, FULLY);
    mem.create_file(&path("/dest/old.zip"), b"PK")
        .await
        .expect("an archive");
    let over = query(
        PlannedWrite::Compress,
        &["/src/a.txt"],
        Some(("mem", "/dest/old.zip")),
        ConflictResolution::Skip,
    );
    assert_eq!(
        verdict(&engine, over).await,
        NOT(NotRollbackableReason::ArchiveOverwrite)
    );
}

#[tokio::test]
async fn a_copy_under_skip_is_rollbackable_and_under_overwrite_only_without_a_clash() {
    let (engine, _, _) = rig().await;
    let skip = query(
        PlannedWrite::Copy,
        &["/src/a.txt"],
        Some(("other", "/dest")),
        ConflictResolution::Skip,
    );
    assert_eq!(verdict(&engine, skip).await, FULLY);
    let overwrite = query(
        PlannedWrite::Copy,
        &["/src/a.txt"],
        Some(("other", "/dest")),
        ConflictResolution::Overwrite,
    );
    assert_eq!(verdict(&engine, overwrite).await, NOT(NotRollbackableReason::Overwrote));
    let no_clash = query(
        PlannedWrite::Copy,
        &["/src/b.txt"],
        Some(("other", "/dest")),
        ConflictResolution::Overwrite,
    );
    assert_eq!(verdict(&engine, no_clash).await, FULLY);
}

#[tokio::test]
async fn a_move_on_one_volume_onto_a_same_named_folder_is_a_merge() {
    let (engine, _, _) = rig().await;
    let merge = query(
        PlannedWrite::Move,
        &["/src/folder"],
        Some(("mem", "/dest")),
        ConflictResolution::Skip,
    );
    assert_eq!(
        verdict(&engine, merge).await,
        NOT(NotRollbackableReason::DirectoryMerge)
    );
    let file_clash = query(
        PlannedWrite::Move,
        &["/src/a.txt"],
        Some(("mem", "/dest")),
        ConflictResolution::Skip,
    );
    assert_eq!(
        verdict(&engine, file_clash).await,
        FULLY,
        "a skipped file journals nothing"
    );
}

#[tokio::test]
async fn a_move_between_volumes_is_rollbackable_like_a_copy() {
    let (engine, _, _) = rig().await;
    let across = query(
        PlannedWrite::Move,
        &["/src/folder", "/src/a.txt"],
        Some(("other", "/dest")),
        ConflictResolution::Skip,
    );
    assert_eq!(verdict(&engine, across).await, FULLY);
}

#[tokio::test]
async fn a_destination_folder_that_isnt_there_yet_holds_no_collision() {
    let (engine, _, _) = rig().await;
    let into_new = query(
        PlannedWrite::Move,
        &["/src/folder"],
        Some(("mem", "/empty/new")),
        ConflictResolution::Skip,
    );
    assert_eq!(verdict(&engine, into_new).await, FULLY);
}

#[tokio::test]
async fn a_place_nothing_serves_cant_be_answered() {
    let (engine, _, _) = rig().await;
    let gone = query(
        PlannedWrite::Copy,
        &["/src/a.txt"],
        Some(("gone", "/dest")),
        ConflictResolution::Skip,
    );
    assert_eq!(
        verdict(&engine, gone).await,
        Reversibility::Unknown(ReversibilityUnknown::PlacesUnresolved)
    );
}

#[tokio::test]
async fn a_destination_that_never_answers_is_unknown_inside_the_budget() {
    let (engine, _, _) = rig().await;
    engine
        .volumes()
        .register("wedged", Arc::new(WedgedVolume::new("Wedged")) as Arc<dyn Volume>);
    // A copy that may overwrite reads the collisions (a skipping one needn't).
    let wedged = ReversibilityQuery {
        kind: PlannedWrite::Copy,
        source_volume_id: "mem".into(),
        sources: vec![path("/src/a.txt")],
        destination: Some(("wedged".into(), "/dest".into())),
        policy: ConflictResolution::Overwrite,
    };
    let answer = tokio::time::timeout(
        Duration::from_secs(5),
        engine.plan_reversibility_within(Deadline::new(Duration::from_millis(300)), wedged),
    )
    .await
    .expect("the verdict comes back on its own budget");
    assert_eq!(
        answer,
        Reversibility::Unknown(ReversibilityUnknown::CheckTimedOut),
        "a destination that never answered can't be called rollbackable"
    );
}

/// `/dest/box.zip` routed to an archive volume, as the app's registry does.
async fn rig_with_a_zip() -> TestOperations {
    let (engine, _, _) = rig().await;
    let archive = Arc::new(InMemoryVolume::new("box.zip"));
    archive
        .create_file(&path("/dest/box.zip/in.txt"), b"inner")
        .await
        .expect("an entry");
    engine.volumes().route(
        cmdr_fs::app_path::AppPath::from_normalized("/dest/box.zip").expect("canonical"),
        cmdr_fs::volume::RoutedKind::Archive,
        archive as Arc<dyn Volume>,
    );
    engine
}

#[tokio::test]
async fn anything_that_rewrites_an_archive_is_a_zip_edit() {
    let engine = rig_with_a_zip().await;
    let zip_edit = NOT(NotRollbackableReason::ZipEditUnsupported);
    let copy_in = query(
        PlannedWrite::Copy,
        &["/src/a.txt"],
        Some(("mem", "/dest/box.zip")),
        ConflictResolution::Skip,
    );
    assert_eq!(verdict(&engine, copy_in).await, zip_edit, "a copy into it");
    let create_in = query(
        PlannedWrite::CreateFolder,
        &[],
        Some(("mem", "/dest/box.zip")),
        ConflictResolution::Skip,
    );
    assert_eq!(verdict(&engine, create_in).await, zip_edit, "a new folder in it");
    let trash_in = query(
        PlannedWrite::Trash,
        &["/dest/box.zip/in.txt"],
        None,
        ConflictResolution::Skip,
    );
    assert_eq!(verdict(&engine, trash_in).await, zip_edit, "a trash inside it");
    let rename_in = query(
        PlannedWrite::Rename { forced: false },
        &["/dest/box.zip/in.txt"],
        None,
        ConflictResolution::Skip,
    );
    assert_eq!(verdict(&engine, rename_in).await, zip_edit, "a rename inside it");
    let move_out = query(
        PlannedWrite::Move,
        &["/dest/box.zip/in.txt"],
        Some(("mem", "/empty")),
        ConflictResolution::Skip,
    );
    assert_eq!(
        verdict(&engine, move_out).await,
        zip_edit,
        "a move out, which deletes the entry"
    );
}

#[tokio::test]
async fn an_extract_is_rollbackable_on_a_copys_terms() {
    let engine = rig_with_a_zip().await;
    let extract = query(
        PlannedWrite::Copy,
        &["/dest/box.zip/in.txt"],
        Some(("mem", "/empty")),
        ConflictResolution::Skip,
    );
    assert_eq!(verdict(&engine, extract).await, FULLY);
}

/// Two local folders on one disk: the native engine, which renames.
#[cfg(unix)]
#[tokio::test]
async fn a_local_move_on_one_filesystem_onto_a_same_named_folder_is_a_merge() {
    let engine = TestOperations::new();
    let (src, dest) = (tempfile::tempdir().expect("src"), tempfile::tempdir().expect("dest"));
    std::fs::create_dir(src.path().join("folder")).expect("a source folder");
    std::fs::write(src.path().join("a.txt"), b"a").expect("a source file");
    std::fs::create_dir(dest.path().join("folder")).expect("a same-named folder");
    std::fs::write(dest.path().join("a.txt"), b"theirs").expect("a same-named file");
    for (id, dir) in [("src-disk", &src), ("dest-disk", &dest)] {
        let volume =
            cmdr_local::LocalPosixVolume::local_folder(id, dir.path(), crate::host::testing::pane_order_host());
        engine.volumes().register(id, Arc::new(volume) as Arc<dyn Volume>);
    }
    let local_move = |sources: Vec<AppPathBuf>| ReversibilityQuery {
        kind: PlannedWrite::Move,
        source_volume_id: "src-disk".into(),
        sources,
        destination: Some(("dest-disk".into(), dest.path().to_string_lossy().into_owned())),
        policy: ConflictResolution::Skip,
    };
    let merge = local_move(vec![crate::testing::app_path_of(&src.path().join("folder"))]);
    assert_eq!(
        verdict(&engine, merge).await,
        NOT(NotRollbackableReason::DirectoryMerge)
    );
    let file_clash = local_move(vec![crate::testing::app_path_of(&src.path().join("a.txt"))]);
    assert_eq!(
        verdict(&engine, file_clash).await,
        FULLY,
        "one filesystem renames, so a skip journals nothing"
    );
}
