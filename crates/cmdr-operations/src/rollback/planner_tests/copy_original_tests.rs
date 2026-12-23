//! Undoing a copy deletes the copy permanently, so it first proves the original is
//! still where it was copied from (`crates/cmdr-operation-log/DETAILS.md` § "A copy's
//! original must still be there"). Copy photos off a card, delete them there, then
//! roll the copy back: without this check the undo removed the only copy left.

use cmdr_fs::app_path;
use cmdr_fs::app_path::AppPath;
use std::sync::Arc;

use super::test_support::*;
use crate::transfer::volume::stats_through_links::StatsThroughLinks;
use cmdr_fs::volume::{InMemoryVolume, Volume};
use cmdr_operation_log::types::{ItemOutcome, OpKind, RollbackState, SkipReason};
use cmdr_operation_log::writer::JournalItem;

/// A finished copy of `/DCIM/a.jpg` from the card to `/photos/a.jpg` on the disk, with
/// the copy still exactly as the operation wrote it. The card holds the original
/// only when `original` is `Some`.
async fn copied_photo(original: Option<&[u8]>) -> (Rig, Arc<InMemoryVolume>, Arc<InMemoryVolume>) {
    let rig = Rig::new();
    let card = Arc::new(InMemoryVolume::new("Card"));
    let disk = Arc::new(InMemoryVolume::new("Disk"));
    if let Some(bytes) = original {
        put(&card, "/DCIM/a.jpg", bytes).await;
    }
    put(&disk, "/photos/a.jpg", b"photo").await;
    rig.register("card", card.clone());
    rig.register("disk", disk.clone());
    rig.seed(
        "op",
        OpKind::Copy,
        "card",
        Some("disk"),
        RollbackState::Rollbackable,
        vec![file_unit(0, "card", "/DCIM/a.jpg", "disk", "/photos/a.jpg", 5)],
    );
    (rig, card, disk)
}

fn only_skip_is(report: &cmdr_operation_log::rollback::RollbackReport, reason: SkipReason) -> bool {
    report.skips.len() == 1 && report.skips[0].reason == reason && report.skips[0].count == 1
}

#[tokio::test]
async fn undoing_a_copy_whose_original_is_gone_keeps_the_copy() {
    let (rig, _card, disk) = copied_photo(None).await;

    let report = rig.rollback("op").await;

    assert_eq!((report.reversed, report.skipped), (0, 1), "{report:?}");
    assert!(only_skip_is(&report, SkipReason::OriginalGone), "{:?}", report.skips);
    assert_eq!(report.final_state, RollbackState::PartiallyRolledBack);
    assert_eq!(read(&disk, "/photos/a.jpg").await, b"photo", "the only copy left stays");
    let items = rig.read_items("op");
    assert_eq!(items[0].outcome, ItemOutcome::Skipped);
    assert_eq!(items[0].rollback_skip_reason, Some(SkipReason::OriginalGone));
}

/// The original is still at its path but is no longer the file that was copied (its
/// size changed): the copy is the only one left of what was copied, so it stays.
#[tokio::test]
async fn undoing_a_copy_whose_original_changed_size_keeps_the_copy() {
    let (rig, _card, disk) = copied_photo(Some(b"edited-since")).await;

    let report = rig.rollback("op").await;

    assert!(only_skip_is(&report, SkipReason::OriginalGone), "{:?}", report.skips);
    assert!(exists(&disk, "/photos/a.jpg").await);
}

#[tokio::test]
async fn undoing_a_copy_whose_original_is_still_there_removes_the_copy() {
    let (rig, card, disk) = copied_photo(Some(b"photo")).await;

    let report = rig.rollback("op").await;

    assert_eq!(report.final_state, RollbackState::RolledBack, "{report:?}");
    assert!(!exists(&disk, "/photos/a.jpg").await);
    assert_eq!(read(&card, "/DCIM/a.jpg").await, b"photo", "the original is untouched");
}

/// Saved again at the same size (a changed digit, a database): the copy holds the only bytes
/// from before, so it stays. `copy_original_undo_tests.rs` runs the copy itself over each route.
#[tokio::test]
async fn undoing_a_copy_whose_original_changed_at_the_same_size_keeps_the_copy() {
    for (recorded, live, kept) in [
        (MT, Some(MT), None),
        (MT, Some(MT + 60), Some(SkipReason::OriginalGone)),
        // Put back from a backup, or a clock set back: another version all the same.
        (MT, Some(MT - 60), Some(SkipReason::OriginalGone)),
        (MT, None, Some(SkipReason::UnverifiablePrecondition)),
    ] {
        let rig = Rig::new();
        let card = Arc::new(InMemoryVolume::new("Card"));
        put(&card, "/DCIM/a.jpg", b"photo").await;
        card.set_modified_at(app_path!("/DCIM/a.jpg"), live);
        let disk = Arc::new(InMemoryVolume::new("Disk"));
        put(&disk, "/photos/a.jpg", b"photo").await;
        rig.register("card", card);
        rig.register("disk", disk.clone());
        let row = JournalItem {
            source_mtime: Some(recorded as i64),
            ..file_unit(0, "card", "/DCIM/a.jpg", "disk", "/photos/a.jpg", 5)
        };
        rig.seed(
            "op",
            OpKind::Copy,
            "card",
            Some("disk"),
            RollbackState::Rollbackable,
            vec![row],
        );

        let report = rig.rollback("op").await;

        match kept {
            Some(reason) => assert!(only_skip_is(&report, reason), "{live:?}: {report:?}"),
            None => assert_eq!(report.skipped, 0, "{live:?}: {report:?}"),
        }
        assert_eq!(exists(&disk, "/photos/a.jpg").await, kept.is_some(), "{live:?}");
    }
}

/// A source volume the planner can't reach for this item can't prove the original
/// is there, so the copy stays: never delete on doubt. (The op-level gate refuses an
/// unregistered volume before any item runs; this is the planner's own floor.)
#[tokio::test]
async fn undoing_a_copy_whose_source_volume_is_missing_keeps_the_copy() {
    let rig = Rig::new();
    let disk = Arc::new(InMemoryVolume::new("Disk"));
    put(&disk, "/photos/a.jpg", b"photo").await;
    rig.register("disk", disk.clone());
    rig.seed(
        "op",
        OpKind::Copy,
        "card",
        Some("disk"),
        RollbackState::Rollbackable,
        vec![file_unit(0, "card", "/DCIM/a.jpg", "disk", "/photos/a.jpg", 5)],
    );

    let report = rig.rollback("op").await;

    assert!(
        only_skip_is(&report, SkipReason::UnverifiablePrecondition),
        "{:?}",
        report.skips
    );
    assert!(exists(&disk, "/photos/a.jpg").await);
}

/// A source volume whose root was narrowed answers `NotFound` for a path above it.
/// That's not proof the original is gone, only that it's out of reach: unverifiable,
/// and the copy stays.
#[tokio::test]
async fn undoing_a_copy_whose_original_is_out_of_the_source_roots_reach_keeps_the_copy() {
    let rig = Rig::new();
    let server = Arc::new(InMemoryVolume::new("NAS"));
    put(&server, "/share/old/a.jpg", b"photo").await;
    let disk = Arc::new(InMemoryVolume::new("Disk"));
    put(&disk, "/photos/a.jpg", b"photo").await;
    rig.vm.register("nas", RootFenced::over(&server, "/share/new"));
    rig.register("disk", disk.clone());
    rig.seed(
        "op",
        OpKind::Copy,
        "nas",
        Some("disk"),
        RollbackState::Rollbackable,
        vec![file_unit(0, "nas", "/share/old/a.jpg", "disk", "/photos/a.jpg", 5)],
    );

    let report = rig.rollback("op").await;

    assert!(
        only_skip_is(&report, SkipReason::UnverifiablePrecondition),
        "{:?}",
        report.skips
    );
    assert!(exists(&disk, "/photos/a.jpg").await);
}

/// "Roll back the rest" rechecks the original: once it's back, the copy goes.
#[tokio::test]
async fn finishing_the_rollback_removes_the_copy_once_the_original_is_back() {
    let (rig, card, disk) = copied_photo(None).await;
    let first = rig.rollback_as("op", "inv-1").await;
    assert_eq!(first.final_state, RollbackState::PartiallyRolledBack);

    card.create_directory(app_path!("/DCIM")).await.ok();
    put(&card, "/DCIM/a.jpg", b"photo").await;
    let second = rig.rollback_as("op", "inv-2").await;

    assert_eq!(second.final_state, RollbackState::RolledBack, "{second:?}");
    assert!(!exists(&disk, "/photos/a.jpg").await);
}

/// Copy a file within a server, then link its old place to the copy, by the folder or by the
/// file itself. The server's stat follows either link, so what it answers for the original is
/// the copy: deleting that would delete the only bytes there are. A link that was there before
/// the copy is an ordinary way to a file, so it still undoes.
#[tokio::test]
async fn undoing_a_copy_within_a_server_keeps_it_when_the_original_is_now_a_link_to_it() {
    const BEFORE: u64 = SEEDED_AT - 60;
    const SINCE: u64 = SEEDED_AT + 60;
    for (link, target, dated, kept) in [
        ("/old", "/new", Some(SINCE), Some(SkipReason::OriginalGone)),
        ("/old/a.jpg", "/new/a.jpg", Some(SINCE), Some(SkipReason::OriginalGone)),
        ("/old", "/new", None, Some(SkipReason::UnverifiablePrecondition)),
        ("/old", "/real", Some(BEFORE), None),
        ("/old/a.jpg", "/real/a.jpg", Some(BEFORE), None),
    ] {
        let what = format!("{link} -> {target}, {dated:?}");
        let rig = Rig::new();
        let server = Arc::new(InMemoryVolume::new("NAS"));
        mkdir(&server, "/new").await;
        mkdir(&server, "/real").await;
        put(&server, "/new/a.jpg", b"photo").await;
        put(&server, "/real/a.jpg", b"photo").await;
        if link != "/old" {
            mkdir(&server, "/old").await;
        }
        server.plant_symlink(std::path::Path::new(link), std::path::Path::new(target));
        let link = AppPath::from_normalized(link).expect("a canonical path");
        server.set_modified_at(link, dated);
        rig.vm.register("nas", StatsThroughLinks::over(&server));
        let row = JournalItem {
            source_mtime: Some(MT as i64),
            ..file_unit(0, "nas", "/old/a.jpg", "nas", "/new/a.jpg", 5)
        };
        rig.seed(
            "op",
            OpKind::Copy,
            "nas",
            Some("nas"),
            RollbackState::Rollbackable,
            vec![row],
        );

        let report = rig.rollback("op").await;

        match kept {
            Some(reason) => assert!(only_skip_is(&report, reason), "{what}: {report:?}"),
            None => assert_eq!(report.skipped, 0, "{what}: {report:?}"),
        }
        assert_eq!(exists(&server, "/new/a.jpg").await, kept.is_some(), "{what}");
    }
}

/// The mirror: the copy was deleted and its folder linked back to the original, to save space.
/// What answers at the copy's path is then the original, and a server's row names no node to
/// tell them apart, so removing "the copy" would delete the original.
#[tokio::test]
async fn undoing_a_copy_within_a_server_spares_the_original_when_the_copys_folder_now_links_to_it() {
    for (dated, kept) in [
        (Some(SEEDED_AT + 60), Some(SkipReason::Drift)),
        (None, Some(SkipReason::UnverifiablePrecondition)),
        // A link that was there before the copy: the copy landed through it.
        (Some(SEEDED_AT - 60), None),
    ] {
        let rig = Rig::new();
        let server = Arc::new(InMemoryVolume::new("NAS"));
        mkdir(&server, "/old").await;
        put(&server, "/old/a.jpg", b"photo").await;
        let leads_to = if kept.is_some() { "/old" } else { "/real" };
        if kept.is_none() {
            mkdir(&server, "/real").await;
            put(&server, "/real/a.jpg", b"photo").await;
        }
        server.plant_symlink(std::path::Path::new("/new"), std::path::Path::new(leads_to));
        server.set_modified_at(app_path!("/new"), dated);
        rig.vm.register("nas", StatsThroughLinks::over(&server));
        let row = JournalItem {
            source_mtime: Some(MT as i64),
            ..file_unit(0, "nas", "/old/a.jpg", "nas", "/new/a.jpg", 5)
        };
        rig.seed(
            "op",
            OpKind::Copy,
            "nas",
            Some("nas"),
            RollbackState::Rollbackable,
            vec![row],
        );

        let report = rig.rollback("op").await;

        match kept {
            Some(reason) => assert!(only_skip_is(&report, reason), "{dated:?}: {report:?}"),
            None => assert!(!exists(&server, "/real/a.jpg").await, "{dated:?}: {report:?}"),
        }
        assert_eq!(read(&server, "/old/a.jpg").await, b"photo", "{dated:?}");
    }
}
