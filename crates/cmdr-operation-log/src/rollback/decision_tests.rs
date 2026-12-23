//! The rollback planner's pure decision helpers (`verify_snapshot`,
//! `classify_self_collision`, `listing_confirms_twin`, `inverse_action`, …),
//! unit-tested in isolation.
//!
//! The per-kind reversal runs end to end against the write engine's real
//! executor, so those cells live app-side, beside it
//! (`crates/cmdr-operations/src/rollback/planner_tests/`).

use super::*;
use crate::types::{EntryType, OpKind, RollbackState};
use cmdr_fs::app_path::AppPath;
use cmdr_fs::entry::FileEntry;

/// A canonical app path literal.
fn app(text: &str) -> &AppPath {
    AppPath::from_normalized(text).expect("a canonical literal")
}

/// A fixed mtime the snapshots and live entries agree on.
const MT: u64 = 1_700_000_000;

fn entry(name: &str, inode: Option<u64>, size: Option<u64>, mtime: Option<u64>) -> FileEntry {
    FileEntry {
        size,
        modified_at: mtime,
        inode,
        ..FileEntry::test_row(name, format!("/{name}"), false, false)
    }
}

#[test]
fn verify_snapshot_match_drift_unverifiable() {
    let live = entry("f", None, Some(10), Some(MT));
    // Both fields recorded and equal ⇒ Match.
    assert_eq!(
        verify_snapshot(Some(10), Some(MT as i64), live.size, live.modified_at),
        SnapshotVerdict::Match
    );
    // A recorded field differs ⇒ Drift.
    assert_eq!(
        verify_snapshot(Some(10), Some(MT as i64 + 1), live.size, live.modified_at),
        SnapshotVerdict::Drift
    );
    assert_eq!(
        verify_snapshot(Some(11), Some(MT as i64), live.size, live.modified_at),
        SnapshotVerdict::Drift
    );
    // Only size recorded (volume transfers carry no mtime), and it matches ⇒ Match.
    assert_eq!(
        verify_snapshot(Some(10), None, live.size, live.modified_at),
        SnapshotVerdict::Match
    );
    // A recorded field whose live counterpart is absent ⇒ Unverifiable (fail safe).
    let no_mtime = entry("f", None, Some(10), None);
    assert_eq!(
        verify_snapshot(Some(10), Some(MT as i64), no_mtime.size, no_mtime.modified_at),
        SnapshotVerdict::Unverifiable
    );
    // Nothing recorded ⇒ nothing to prove identity on ⇒ Unverifiable.
    assert_eq!(
        verify_snapshot(None, None, live.size, live.modified_at),
        SnapshotVerdict::Unverifiable
    );
}

#[test]
fn self_collision_is_decided_by_identity_never_by_folding() {
    let classify = |same_volume: bool, from: &str, to: &str, a: &FileEntry, b: &FileEntry| {
        classify_self_collision(same_volume, app(from), app(to), a, b)
    };
    let twin = |parent: &str, from: &str, to: &str| SpellingTwin {
        parent: app(parent).to_owned(),
        from_name: from.to_string(),
        to_name: to.to_string(),
    };
    // Real inodes (LocalPosix, hard-linked files): same inode ⇒ self.
    let a = entry("dog.JPG", Some(7), Some(1), Some(MT));
    let b = entry("dog.jpg", Some(7), Some(1), Some(MT));
    assert_eq!(classify(true, "/d/dog.JPG", "/d/dog.jpg", &a, &b), SelfCollision::Same);
    // Different inodes ⇒ a real collision, even on the same path.
    let c = entry("dog.jpg", Some(9), Some(1), Some(MT));
    assert_eq!(
        classify(true, "/d/dog.jpg", "/d/dog.jpg", &a, &c),
        SelfCollision::Different
    );
    // A shared inode under a genuinely different name is a hard link we'd replace.
    assert_eq!(
        classify(true, "/d/cat.jpg", "/d/dog.jpg", &a, &b),
        SelfCollision::Different
    );

    // No inodes (MTP/SMB/SFTP), same volume, case-only difference ⇒ the listing
    // decides; folding alone is never proof (#511).
    let x = entry("dog.JPG", None, Some(1), Some(MT));
    let y = entry("dog.jpg", None, Some(1), Some(MT));
    assert_eq!(
        classify(true, "/d/dog.JPG", "/d/dog.jpg", &x, &y),
        SelfCollision::AskTheListings(vec![twin("/d", "dog.JPG", "dog.jpg")])
    );
    // A normalization-only difference, and a case-only folder in the middle.
    assert_eq!(
        classify(true, "/Cafe\u{0301}.txt", "/Café.txt", &x, &y),
        SelfCollision::AskTheListings(vec![twin("/", "Cafe\u{0301}.txt", "Café.txt")])
    );
    assert_eq!(
        classify(true, "/srv/media/a.txt", "/srv/Media/a.txt", &x, &y),
        SelfCollision::AskTheListings(vec![twin("/srv", "media", "Media")])
    );
    // A remote root keeps its `scheme://` in the parent the listing asks for.
    assert_eq!(
        classify(true, "sftp://nas/srv/img.jpg", "sftp://nas/srv/IMG.JPG", &x, &y),
        SelfCollision::AskTheListings(vec![twin("sftp://nas/srv", "img.jpg", "IMG.JPG")])
    );
    // A twin directly under a remote root asks the listing of the root as a volume
    // spells it, `sftp://nas/` (the app path's parent; `Path::parent` said `sftp://nas`).
    assert_eq!(
        classify(true, "sftp://nas/img.jpg", "sftp://nas/IMG.JPG", &x, &y),
        SelfCollision::AskTheListings(vec![twin("sftp://nas/", "img.jpg", "IMG.JPG")])
    );
    // On Windows a name holding `\` stays one name (a remote one can), so the depths
    // match and the twin is found; `Path::components` split it there.
    assert_eq!(
        classify(true, "sftp://nas/a\\b/img.jpg", "sftp://nas/a\\b/IMG.JPG", &x, &y),
        SelfCollision::AskTheListings(vec![twin("sftp://nas/a\\b", "img.jpg", "IMG.JPG")])
    );
    // Two roots never twin, whatever their names.
    assert_eq!(
        classify(true, "sftp://nas/img.jpg", "sftp://NAS/img.jpg", &x, &y),
        SelfCollision::Different
    );
    // No inodes, DIFFERENT volume, same relative path ⇒ NOT self (the occupant is a
    // genuinely different file — a move-back must never overwrite it).
    assert_eq!(classify(false, "/a.txt", "/a.txt", &x, &y), SelfCollision::Different);
    // No inodes, same volume, genuinely different sibling ⇒ not self.
    assert_eq!(
        classify(true, "/d/cat.jpg", "/d/dog.jpg", &x, &y),
        SelfCollision::Different
    );
}

#[test]
fn a_listing_confirms_a_twin_only_when_it_holds_just_the_landed_spelling() {
    let twin = SpellingTwin {
        parent: app("/d").to_owned(),
        from_name: "img.jpg".to_string(),
        to_name: "IMG.JPG".to_string(),
    };
    let listing = |names: &[&str]| -> Vec<FileEntry> { names.iter().map(|n| entry(n, None, None, None)).collect() };
    // Case-insensitive volume: only the landed spelling is stored.
    assert!(listing_confirms_twin(&listing(&["img.jpg", "other"]), &twin));
    // Case-sensitive volume holding both: two entries.
    assert!(!listing_confirms_twin(&listing(&["img.jpg", "IMG.JPG"]), &twin));
    // Only the target spelling, or neither: nothing proves it's one entry.
    assert!(!listing_confirms_twin(&listing(&["IMG.JPG"]), &twin));
    assert!(!listing_confirms_twin(&listing(&[]), &twin));
}

#[test]
fn pure_mapping_helpers() {
    assert_eq!(inverse_kind(OpKind::Copy), OpKind::Delete);
    assert_eq!(inverse_kind(OpKind::CreateFolder), OpKind::Delete);
    assert_eq!(inverse_kind(OpKind::ArchiveEdit), OpKind::Delete);
    assert_eq!(inverse_kind(OpKind::Move), OpKind::Move);
    assert_eq!(inverse_kind(OpKind::Trash), OpKind::Move);
    assert_eq!(inverse_kind(OpKind::Rename), OpKind::Rename);

    assert_eq!(
        inverse_action(OpKind::Copy, EntryType::File),
        Some(InverseAction::RemoveCopyIfOriginalStays)
    );
    assert_eq!(
        inverse_action(OpKind::Copy, EntryType::Dir),
        Some(InverseAction::RemoveDirIfEmpty)
    );
    assert_eq!(
        inverse_action(OpKind::CreateFolder, EntryType::Dir),
        Some(InverseAction::RemoveDirIfEmpty)
    );
    assert_eq!(
        inverse_action(OpKind::Move, EntryType::File),
        Some(InverseAction::RestoreMove)
    );
    assert_eq!(
        inverse_action(OpKind::CreateFile, EntryType::File),
        Some(InverseAction::RemoveFileIfUnchanged)
    );
    assert_eq!(
        inverse_action(OpKind::ArchiveEdit, EntryType::File),
        Some(InverseAction::RemoveArchiveIfOriginalsStay)
    );
    assert_eq!(inverse_action(OpKind::Delete, EntryType::File), None);

    let fresh = RollbackState::Rollbackable;
    assert_eq!(resolve_final_state(ran(3, 0), false, fresh), RollbackState::RolledBack);
    assert_eq!(
        resolve_final_state(ran(2, 1), false, fresh),
        RollbackState::PartiallyRolledBack
    );
    // A full pass, all skipped ⇒ partial ("Roll back the rest" retries the skips).
    assert_eq!(
        resolve_final_state(ran(0, 3), false, fresh),
        RollbackState::PartiallyRolledBack
    );
    // A vacuously-empty op is fully undone.
    assert_eq!(resolve_final_state(ran(0, 0), false, fresh), RollbackState::RolledBack);
    // Stopped with nothing reversed ⇒ back to rollbackable (a clean retry).
    assert_eq!(resolve_final_state(ran(0, 0), true, fresh), RollbackState::Rollbackable);
    // Stopped after reversing some ⇒ partial.
    assert_eq!(
        resolve_final_state(ran(3, 0), true, fresh),
        RollbackState::PartiallyRolledBack
    );
}

/// A run's tally with nothing left out by a selection.
fn ran(reversed: u64, skipped: u64) -> RunTally {
    RunTally {
        reversed,
        skipped,
        left_out: 0,
        never_happened: 0,
    }
}

/// A row a selection left out still awaits reversal, so a run that left one out is
/// never `RolledBack`, however clean the rows it took went; a stop still decides by
/// what came back.
#[test]
fn a_run_that_left_rows_out_stays_partial() {
    let left = |reversed, skipped| RunTally {
        reversed,
        skipped,
        left_out: 2,
        never_happened: 0,
    };
    for before in [RollbackState::Rollbackable, RollbackState::PartiallyRolledBack] {
        assert_eq!(
            resolve_final_state(left(3, 0), false, before),
            RollbackState::PartiallyRolledBack
        );
        assert_eq!(
            resolve_final_state(left(3, 1), false, before),
            RollbackState::PartiallyRolledBack
        );
        assert_eq!(
            resolve_final_state(left(3, 0), true, before),
            RollbackState::PartiallyRolledBack
        );
        assert_eq!(resolve_final_state(left(0, 0), true, before), untouched_state(before));
    }
}

/// Finishing a partial rollback never forgets what an earlier run reversed.
#[test]
fn a_run_over_a_partial_op_resolves_without_forgetting_the_earlier_run() {
    let partial = RollbackState::PartiallyRolledBack;
    // Every held-back item came back ⇒ done.
    assert_eq!(
        resolve_final_state(ran(2, 0), false, partial),
        RollbackState::RolledBack
    );
    // Some still held back ⇒ still partial.
    assert_eq!(
        resolve_final_state(ran(1, 1), false, partial),
        RollbackState::PartiallyRolledBack
    );
    // An empty pass proves nothing came back ⇒ still partial, never `RolledBack`.
    assert_eq!(
        resolve_final_state(ran(0, 0), false, partial),
        RollbackState::PartiallyRolledBack
    );
    // A pass whose only rows were writes that never happened found all there was ⇒ done.
    let met_only_writes_that_never_happened = RunTally {
        never_happened: 2,
        ..ran(0, 0)
    };
    assert_eq!(
        resolve_final_state(met_only_writes_that_never_happened, false, partial),
        RollbackState::RolledBack
    );
    // Stopped before reversing anything ⇒ still partial, never a clean `Rollbackable`.
    assert_eq!(
        resolve_final_state(ran(0, 0), true, partial),
        RollbackState::PartiallyRolledBack
    );
    assert_eq!(untouched_state(partial), RollbackState::PartiallyRolledBack);
    assert_eq!(
        untouched_state(RollbackState::Rollbackable),
        RollbackState::Rollbackable
    );
}
