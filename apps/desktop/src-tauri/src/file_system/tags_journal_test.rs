use std::sync::Arc;

use super::*;
use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::volume::{InMemoryVolume, Volume, XattrReadMode};
use cmdr_operation_log::store::{
    OperationItemRow, OperationRow, open_read_connection, read_operation_items, recent_operations,
};
use cmdr_operation_log::types::RollbackState;
use cmdr_operations::testing::TestOperationLog;

use crate::file_system::tags::TAGS_XATTR;
use crate::file_system::tags_io::{apply_merge, clear_tags, read_for_merge, toggle_colors};
use cmdr_fs::entry::TagRef;

fn tag(name: &str, color: u8) -> TagRef {
    TagRef {
        name: name.to_string(),
        color,
    }
}

/// Files on an in-memory volume, registered under an id of its own.
struct Share {
    id: &'static str,
    volume: Arc<InMemoryVolume>,
}

impl Share {
    async fn new(id: &'static str, files: &[(&str, &[TagRef])]) -> Self {
        let volume = Arc::new(InMemoryVolume::new("Share"));
        for (path, tags) in files {
            volume.create_file(&app(path), b"x").await.expect("a file");
            if !tags.is_empty() {
                let value = encode_tags_plist(tags).expect("encodes");
                volume
                    .write_xattr(&app(path), TAGS_XATTR, &value)
                    .await
                    .expect("tagged");
            }
        }
        crate::file_system::volume::manager::get_volume_manager().register(
            &cmdr_fs::testing::test_volume_id(id),
            Arc::clone(&volume) as Arc<dyn Volume>,
        );
        Self { id, volume }
    }

    async fn tags(&self, path: &str) -> Vec<TagRef> {
        let answer = self
            .volume
            .read_xattr_many(&[app(path)], TAGS_XATTR, XattrReadMode::Verified)
            .await
            .remove(0);
        crate::file_system::tags::parse_tags_plist(&answer.expect("readable").unwrap_or_default())
    }
}

fn app(path: &str) -> AppPathBuf {
    AppPath::from_normalized(path).expect("a canonical path").to_owned()
}

/// The one `tag` operation `log` holds, and its rows as the database has them.
fn journaled(log: &TestOperationLog) -> (OperationRow, Vec<OperationItemRow>) {
    let conn = open_read_connection(log.db()).expect("read conn");
    let mut ops = recent_operations(&conn, 10).expect("operations");
    assert_eq!(ops.len(), 1, "one action is one operation");
    let op = ops.remove(0);
    let rows = read_operation_items(&conn, &op.op_id, 10).expect("rows");
    (op, rows)
}

fn names(rows: &[OperationItemRow], outcome: ItemOutcome) -> Vec<&str> {
    let kept = rows.iter().filter(|row| row.outcome == outcome);
    kept.map(|row| row.source_name.as_str()).collect()
}

/// The operation and its rows are in the history before the first file is written, so a crash
/// anywhere after that keeps the undo. A failure partway keeps what landed.
#[tokio::test]
async fn the_history_knows_every_file_before_the_first_is_written() {
    let log = TestOperationLog::new("tags-journal-ahead");
    let mut writes = TagWrites::on(log.log(), Initiator::User);
    let files = ["/a.txt", "/b.txt"].map(|path| TagWrite::new("v", path, None, b"red".to_vec()));

    let mut chunk = writes.intend(files.to_vec(), 2).await;

    let (op, rows) = journaled(&log);
    assert_eq!((op.kind, op.execution_status), (OpKind::Tag, ExecutionStatus::Running));
    assert_eq!((op.item_count, op.source_volume_id.as_deref()), (2, Some("v")));
    assert_eq!(names(&rows, ItemOutcome::Pending), ["a.txt", "b.txt"]);
    assert_eq!(
        rows[0].tags.as_ref().map(|tags| tags.before.clone()),
        Some(no_tags_value()),
        "an undo writes the empty array back, never removes the attribute"
    );

    // The second write is refused.
    chunk.wrote(0);
    writes.settle(chunk, 1);
    assert_eq!(writes.changed_count(), 1);
    let id = writes.finish(false).expect("the operation");

    let (op, rows) = journaled(&log);
    assert_eq!(op.op_id, id.as_str());
    assert_eq!(op.execution_status, ExecutionStatus::Failed);
    assert_eq!((op.items_done, op.item_count), (1, 2), "how far it got, of the plan");
    assert_eq!(op.rollback_state, RollbackState::Rollbackable);
    assert_eq!(names(&rows, ItemOutcome::Done), ["a.txt"]);
    assert_eq!(rows.len(), 1, "what was never written leaves no row");
}

/// Two colors toggled over two files are one write and one row a file, the second color decided on
/// what the first leaves. A file given twice is written once, and one that ends as it began isn't.
#[tokio::test]
async fn toggling_two_colors_writes_and_journals_each_file_once() {
    let red = tag("Red", 6);
    let share = Share::new(
        "tags-journal-toggle",
        &[("/red.txt", std::slice::from_ref(&red)), ("/plain.txt", &[])],
    )
    .await;
    let log = TestOperationLog::new("tags-journal-toggle");
    let mut writes = TagWrites::on(log.log(), Initiator::User);
    let paths = ["/red.txt", "/plain.txt", "/plain.txt"].map(String::from).to_vec();

    let outcome = toggle_colors(Some(share.id), paths.clone(), &[6, 4], &mut writes)
        .await
        .expect("toggled");

    let both = vec![red.clone(), tag("Blue", 4)];
    assert_eq!(outcome.updates.len(), 3);
    assert!(outcome.updates.iter().all(|(_, tags)| *tags == both));
    assert_eq!(
        (share.tags("/red.txt").await, share.tags("/plain.txt").await),
        (both.clone(), both)
    );
    assert_eq!(writes.changed_count(), 2);
    writes.finish(true).expect("journaled");
    let (op, rows) = journaled(&log);
    assert_eq!((op.item_count, op.items_done), (2, 2));
    assert_eq!(names(&rows, ItemOutcome::Done), ["red.txt", "plain.txt"]);

    // On and off again changes nothing, so there's nothing to write or undo.
    let mut writes = TagWrites::on(log.log(), Initiator::User);
    toggle_colors(Some(share.id), paths, &[2, 2], &mut writes)
        .await
        .expect("toggled");
    assert_eq!(writes.finish(true), None);
    assert_eq!(journaled(&log).0.op_id, op.op_id, "no second operation");
}

/// A real `set` and `clear` on a local disk journal each file's exact prior bytes,
/// colorless tags and an undecodable value included, under the initiator the caller
/// named, as a rollbackable `tag` operation.
#[tokio::test]
async fn a_tag_write_journals_each_files_exact_prior_value() {
    const DISK: &str = "tags-journal-test-disk";
    let disk = cmdr_local::LocalPosixVolume::local_folder("Disk", "/", cmdr_fs::volume::host::VolumeHost::detached());
    crate::file_system::volume::manager::get_volume_manager()
        .register(&cmdr_fs::testing::test_volume_id(DISK), Arc::new(disk));
    let dir = crate::test_support::TestDir::new(&format!("tags_journal_{}", std::process::id()));
    let custom = dir.join("custom.txt");
    let garbled = dir.join("garbled.txt");
    std::fs::write(&custom, b"x").unwrap();
    std::fs::write(&garbled, b"x").unwrap();
    let custom_before = encode_tags_plist(&[tag("Important", 0), tag("Red", 6)]).unwrap();
    xattr::set(&custom, TAGS_XATTR, &custom_before).unwrap();
    xattr::set(&garbled, TAGS_XATTR, b"garbage").unwrap();
    let custom_path = custom.to_string_lossy().into_owned();
    let garbled_path = garbled.to_string_lossy().into_owned();

    let log = TestOperationLog::new("tags-journal");
    let mut writes = TagWrites::on(log.log(), Initiator::AiClient);
    let (current, _skipped) = read_for_merge(Some(DISK), vec![custom_path.clone()]).await;
    apply_merge(current, |_| vec![tag("Blue", 4)], &mut writes)
        .await
        .unwrap();
    clear_tags(Some(DISK), vec![garbled_path.clone()], &mut writes)
        .await
        .unwrap();
    let op_id = writes.finish(true).expect("journaled");

    let conn = open_read_connection(log.db()).expect("read conn");
    let op = recent_operations(&conn, 10)
        .unwrap()
        .into_iter()
        .find(|op| op.op_id == op_id.as_str())
        .expect("the tag op");
    assert_eq!(op.kind, OpKind::Tag);
    assert_eq!(op.initiator, Initiator::AiClient);
    assert_eq!(op.rollback_state, RollbackState::Rollbackable);
    assert_eq!(op.source_volume_id.as_deref(), Some(DISK));
    let items = read_operation_items(&conn, op_id.as_str(), 10).unwrap();
    assert_eq!(items.len(), 2);
    let custom_row = items[0].tags.as_ref().expect("tag values");
    assert_eq!(
        custom_row.before, custom_before,
        "colorless and colored tags, byte for byte"
    );
    assert_eq!(Some(custom_row.after.clone()), xattr::get(&custom, TAGS_XATTR).unwrap());
    let garbled_row = items[1].tags.as_ref().expect("tag values");
    assert_eq!(
        garbled_row.before, b"garbage",
        "a clear keeps even a value it can't decode"
    );
}

/// A file whose tags can't be read is skipped with a typed reason and never written, so a
/// clear can't change anything it couldn't put back.
#[tokio::test]
async fn a_clear_skips_a_file_it_cannot_read_and_journals_nothing_for_it() {
    use crate::file_system::tags::TagReadError;
    use cmdr_fs::volume::VolumeError;

    const DISK: &str = "tags-journal-unreadable-disk";
    let disk = cmdr_local::LocalPosixVolume::local_folder("Disk", "/", cmdr_fs::volume::host::VolumeHost::detached());
    crate::file_system::volume::manager::get_volume_manager()
        .register(&cmdr_fs::testing::test_volume_id(DISK), Arc::new(disk));
    let dir = crate::test_support::TestDir::new(&format!("tags_journal_unreadable_{}", std::process::id()));
    let gone = dir.join("gone.txt").to_string_lossy().into_owned();

    let mut writes = TagWrites::unrecorded();
    let outcome = clear_tags(Some(DISK), vec![gone.clone()], &mut writes)
        .await
        .expect("a skip, not a refusal");

    assert!(outcome.updates.is_empty(), "nothing cleared");
    assert_eq!(outcome.skipped.len(), 1);
    assert_eq!(outcome.skipped[0].path, gone);
    assert!(matches!(
        outcome.skipped[0].reason,
        TagReadError::Unreadable(VolumeError::NotFound(_))
    ));
    assert_eq!(writes.changed_count(), 0, "nothing to journal");
}
