//! Undoing an operation a crash cut off between recording a metadata write and saying what became
//! of it: a pending row is undone only where the file holds exactly what the write would have left
//! (`crates/cmdr-operation-log/DETAILS.md` § "A metadata write is recorded before it happens").

use std::sync::Arc;

use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::entry::{FINDER_TAGS_XATTR, TagsChange};
use cmdr_fs::metadata::{AttributeValues, AttributesChange, DosAttributes, UserFlags};
use cmdr_fs::volume::{InMemoryVolume, Volume, XattrReadMode};
use cmdr_operation_log::query::SelectionToggle::Folder;
use cmdr_operation_log::types::{EntryType, ItemOutcome, OpKind, RollbackState, RowRole, SkipReason};
use cmdr_operation_log::writer::JournalItem;

use super::test_support::*;

const BEFORE: &[u8] = b"Important\n0|Red\n6";
const AFTER: &[u8] = b"Blue\n4";
const SOMEONE_ELSES: &[u8] = b"Green\n2";

fn mode(mode: u32) -> AttributeValues {
    AttributeValues {
        mode: Some(mode),
        flags: UserFlags::NONE,
        dos: DosAttributes::NONE,
    }
}

fn row(seq: i64, path: &str, outcome: ItemOutcome) -> JournalItem {
    let (source_dir, source_name) = split(path);
    JournalItem {
        seq,
        entry_type: EntryType::File,
        row_role: RowRole::RollbackUnit,
        source_volume_id: "v".to_string(),
        source_dir,
        source_name,
        dest_volume_id: None,
        dest_dir: None,
        dest_name: None,
        size: None,
        mtime: None,
        outcome,
        overwrote: false,
        dest_identity: None,
        tags: None,
        attributes: None,
        source_mtime: None,
    }
}

fn tagging(seq: i64, path: &str, outcome: ItemOutcome) -> JournalItem {
    JournalItem {
        tags: Some(TagsChange {
            before: BEFORE.to_vec(),
            after: AFTER.to_vec(),
        }),
        ..row(seq, path, outcome)
    }
}

fn changing_mode(seq: i64, path: &str) -> JournalItem {
    JournalItem {
        attributes: Some(AttributesChange {
            before: mode(0o664),
            after: mode(0o644),
        }),
        ..row(seq, path, ItemOutcome::Pending)
    }
}

fn app(path: &str) -> AppPathBuf {
    AppPath::from_normalized(path).expect("a canonical path").to_owned()
}

async fn tags_on(vol: &InMemoryVolume, path: &str) -> Vec<u8> {
    vol.read_xattr_many(&[app(path)], FINDER_TAGS_XATTR, XattrReadMode::Verified)
        .await
        .remove(0)
        .expect("readable")
        .expect("tagged")
}

/// `/untouched`, `/written`, and `/retagged`, each with a pending row, holding what its name says.
async fn three_in_doubt() -> (Rig, Arc<InMemoryVolume>) {
    let rig = Rig::new();
    let v = Arc::new(InMemoryVolume::new("V"));
    let files = [
        ("/untouched", BEFORE),
        ("/written", AFTER),
        ("/retagged", SOMEONE_ELSES),
    ];
    for (path, tags) in files {
        put(&v, path, b"x").await;
        v.write_xattr(&app(path), FINDER_TAGS_XATTR, tags)
            .await
            .expect("tag it");
    }
    rig.register("v", v.clone());
    let rows = files.iter().enumerate();
    rig.seed(
        "op",
        OpKind::Tag,
        "v",
        None,
        RollbackState::Rollbackable,
        rows.map(|(seq, (path, _))| tagging(seq as i64, path, ItemOutcome::Pending))
            .collect(),
    );
    (rig, v)
}

/// What an operation's rows came to, by name.
fn outcomes(rig: &Rig, op_id: &str) -> Vec<(String, ItemOutcome, Option<SkipReason>)> {
    rig.read_items(op_id)
        .into_iter()
        .map(|row| (row.source_name, row.outcome, row.rollback_skip_reason))
        .collect()
}

#[tokio::test]
async fn a_pending_row_is_undone_only_where_its_write_landed() {
    let (rig, v) = three_in_doubt().await;

    let report = rig.rollback_as("op", "undo").await;

    assert_eq!(tags_on(&v, "/written").await, BEFORE, "undone");
    assert_eq!(tags_on(&v, "/untouched").await, BEFORE, "never written, so left alone");
    assert_eq!(tags_on(&v, "/retagged").await, SOMEONE_ELSES, "someone else's by now");
    assert_eq!((report.reversed, report.skipped), (1, 1), "{report:?}");
    assert_eq!(report.skips[0].reason, SkipReason::Drift);
    assert_eq!(report.final_state, RollbackState::PartiallyRolledBack);
    // The write that never happened leaves no trace, in either operation.
    assert_eq!(
        outcomes(&rig, "op"),
        [
            ("written".into(), ItemOutcome::RolledBack, None),
            ("retagged".into(), ItemOutcome::Skipped, Some(SkipReason::Drift)),
        ]
    );
    assert_eq!(
        outcomes(&rig, "undo"),
        [
            ("retagged".into(), ItemOutcome::Skipped, None),
            ("written".into(), ItemOutcome::Done, None),
        ]
    );
}

#[tokio::test]
async fn an_attributes_change_in_doubt_is_undone_the_same_way() {
    let rig = Rig::new();
    let v = Arc::new(InMemoryVolume::new("V"));
    let files = [("/untouched", 0o664), ("/written", 0o644), ("/changed", 0o600)];
    for (path, to) in files {
        put(&v, path, b"x").await;
        let current = v.read_attributes(&app(path)).await.expect("readable");
        v.write_attributes(&app(path), &current.with_values(mode(to)))
            .await
            .expect("lands");
    }
    rig.register("v", v.clone());
    rig.seed(
        "op",
        OpKind::Attributes,
        "v",
        None,
        RollbackState::Rollbackable,
        (0..)
            .zip(files)
            .map(|(seq, (path, _))| changing_mode(seq, path))
            .collect(),
    );

    let report = rig.rollback("op").await;

    let mut modes = Vec::new();
    for (path, _) in files {
        modes.push(v.read_attributes(&app(path)).await.expect("readable").mode);
    }
    assert_eq!(modes, [Some(0o664), Some(0o664), Some(0o600)]);
    assert_eq!((report.reversed, report.skipped), (1, 1), "{report:?}");
    assert_eq!(report.skips[0].reason, SkipReason::Drift);
}

/// A file with no tags attribute is recorded with the empty value as its `before`. One the crash came
/// before still has no attribute, which is no change by anyone. One tagged since is.
#[tokio::test]
async fn a_file_that_never_had_tags_was_never_written() {
    let rig = Rig::new();
    let v = Arc::new(InMemoryVolume::new("V"));
    for path in ["/untouched", "/written", "/tagged-since"] {
        put(&v, path, b"x").await;
    }
    for (path, tags) in [("/written", AFTER), ("/tagged-since", SOMEONE_ELSES)] {
        v.write_xattr(&app(path), FINDER_TAGS_XATTR, tags)
            .await
            .expect("tag it");
    }
    rig.register("v", v.clone());
    let no_tags = cmdr_fs::finder_tags::encode(&[]).expect("encodes");
    let first_tag = |seq, path| JournalItem {
        tags: Some(TagsChange {
            before: no_tags.clone(),
            after: AFTER.to_vec(),
        }),
        ..row(seq, path, ItemOutcome::Pending)
    };
    rig.seed(
        "op",
        OpKind::Tag,
        "v",
        None,
        RollbackState::Rollbackable,
        vec![
            first_tag(0, "/untouched"),
            first_tag(1, "/written"),
            first_tag(2, "/tagged-since"),
        ],
    );

    let report = rig.rollback("op").await;

    assert_eq!((report.reversed, report.skipped), (1, 1), "{report:?}");
    assert_eq!(tags_on(&v, "/written").await, no_tags);
    assert_eq!(
        outcomes(&rig, "op"),
        [
            ("written".into(), ItemOutcome::RolledBack, None),
            ("tagged-since".into(), ItemOutcome::Skipped, Some(SkipReason::Drift)),
        ]
    );
}

/// An operation cut off before any write of its chunk: the undo has nothing to put back and
/// nothing to report, and it's done.
#[tokio::test]
async fn an_undo_that_finds_no_write_happened_says_nothing_and_finishes() {
    let rig = Rig::new();
    let v = Arc::new(InMemoryVolume::new("V"));
    put(&v, "/a", b"x").await;
    v.write_xattr(&app("/a"), FINDER_TAGS_XATTR, BEFORE)
        .await
        .expect("tag it");
    rig.register("v", v.clone());
    rig.seed(
        "op",
        OpKind::Tag,
        "v",
        None,
        // A part of it was undone before: only the write that never happened is left.
        RollbackState::PartiallyRolledBack,
        vec![tagging(0, "/a", ItemOutcome::Pending)],
    );

    let report = rig.rollback("op").await;

    assert_eq!((report.reversed, report.skipped, report.left_out), (0, 0, 0));
    assert_eq!(report.skips, []);
    assert_eq!(report.final_state, RollbackState::RolledBack);
    assert_eq!(rig.read_items("op").len(), 0);
}

/// A person picks from a tree that doesn't show what's in doubt, so an undo of what they picked
/// leaves it, also in a folder the tree doesn't have. "Roll back the rest" takes it.
#[tokio::test]
async fn an_undo_of_picked_items_leaves_the_pending_ones_for_the_rest() {
    let rig = Rig::new();
    let v = Arc::new(InMemoryVolume::new("V"));
    for folder in ["/known", "/other", "/in-doubt"] {
        mkdir(&v, folder).await;
    }
    for path in ["/known/a", "/other/b", "/in-doubt/c"] {
        put(&v, path, b"x").await;
        v.write_xattr(&app(path), FINDER_TAGS_XATTR, AFTER)
            .await
            .expect("tag it");
    }
    rig.register("v", v.clone());
    rig.seed(
        "op",
        OpKind::Tag,
        "v",
        None,
        RollbackState::Rollbackable,
        vec![
            tagging(0, "/known/a", ItemOutcome::Done),
            tagging(1, "/other/b", ItemOutcome::Done),
            tagging(2, "/in-doubt/c", ItemOutcome::Pending),
        ],
    );
    let all_but_other = everything_but(vec![Folder {
        dir_id: rig.dir_id("v", "/other"),
        on: false,
    }]);

    let picked = rig.rollback_selected("op", &all_but_other).await.expect("it runs");

    assert_eq!(
        (picked.reversed, picked.skipped, picked.left_out),
        (1, 0, 2),
        "{picked:?}"
    );
    assert_eq!(tags_on(&v, "/in-doubt/c").await, AFTER);

    let rest = rig.rollback("op").await;

    assert_eq!((rest.reversed, rest.skipped), (2, 0), "{rest:?}");
    assert_eq!(rest.final_state, RollbackState::RolledBack);
    assert_eq!(tags_on(&v, "/in-doubt/c").await, BEFORE);
}
