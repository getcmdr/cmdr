//! Writer tests: the full open→record→finalize→read round-trip, per-`row_role`
//! finalize counts, and the rollback reads + state-mutation messages. The
//! retention prune + dir GC + vacuum tests live in the sibling
//! [`retention_tests`](super::retention_tests) module (split out to keep each test
//! file under the length budget); they share [`fresh`] from here.

use super::*;
use crate::store::{
    OperationLogStore, operation_log_db_path, ops_in_rolling_back, read_inverse_op, read_operation,
    read_operation_items, read_typed_rollback_units, reconstruct_dir_path,
};
use crate::types::{OperationId, test_op_id};
use cmdr_fs::testing::test_volume_id;

/// Open a fresh store + writer over one temp-dir DB. The store owns the schema
/// lifecycle; the writer opens its own write connection. Shared with
/// `retention_tests`.
pub(super) fn fresh() -> (OperationLogStore, OperationLogWriter, tempfile::TempDir) {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = operation_log_db_path(dir.path());
    let store = OperationLogStore::open(&path, &|_| None).expect("open store");
    let writer = OperationLogWriter::spawn(&path).expect("spawn writer");
    (store, writer, dir)
}

fn file_item(seq: i64, src_dir: &str, name: &str, dst_dir: &str) -> JournalItem {
    JournalItem {
        seq,
        entry_type: EntryType::File,
        row_role: RowRole::RollbackUnit,
        source_volume_id: test_volume_id("vol-1"),
        source_dir: src_dir.to_string(),
        source_name: name.to_string(),
        dest_volume_id: Some(test_volume_id("vol-1")),
        dest_dir: Some(dst_dir.to_string()),
        dest_name: Some(name.to_string()),
        size: Some(1024),
        mtime: Some(1_700_000_000),
        outcome: ItemOutcome::Done,
        overwrote: false,
        dest_identity: None,
        tags: None,
        attributes: None,
        source_mtime: None,
    }
}

/// The headline durable-store round-trip: open a grouped copy, record files + a created
/// dir, finalize, and read the whole thing back — one operation row plus its
/// items in `seq` order, dir prefixes interned and reconstructable, leaf names
/// folded. Everything else in the subsystem builds on this working.
#[test]
fn open_record_finalize_round_trips_one_operation() {
    let (store, writer, _dir) = fresh();

    writer
        .open_operation(OpenOperation {
            op_id: OperationId::from_wire("op-1"),
            kind: OpKind::Copy,
            archive_subkind: None,
            initiator: Initiator::User,
            source_volume_id: Some(test_volume_id("vol-1")),
            dest_volume_id: Some(test_volume_id("vol-1")),
            item_count: 3,
            started_at: 100,
            rolls_back_op_id: None,
            execution_status: ExecutionStatus::Running,
        })
        .expect("open");

    // Two copied files under /dst, plus the /dst dir the copy created (sequenced
    // AFTER its contents so a seq DESC rollback removes files before the dir).
    let created_dir = JournalItem {
        seq: 2,
        entry_type: EntryType::Dir,
        row_role: RowRole::RollbackUnit,
        source_volume_id: test_volume_id("vol-1"),
        source_dir: "/src".to_string(),
        source_name: "dst".to_string(),
        dest_volume_id: Some(test_volume_id("vol-1")),
        dest_dir: Some("/".to_string()),
        dest_name: Some("dst".to_string()),
        size: None,
        mtime: None,
        outcome: ItemOutcome::Done,
        overwrote: false,
        dest_identity: None,
        tags: None,
        attributes: None,
        source_mtime: None,
    };
    writer
        .record_items(
            &OperationId::from_wire("op-1"),
            vec![
                file_item(0, "/src", "Photo.JPG", "/dst"),
                file_item(1, "/src", "notes.txt", "/dst"),
                created_dir,
            ],
        )
        .expect("record");

    let outcome = writer
        .finalize_operation(FinalizeOperation {
            op_id: OperationId::from_wire("op-1"),
            execution_status: ExecutionStatus::Done,
            rollback_state: RollbackState::Rollbackable,
            not_rollbackable_reason: None,
            archive_subkind: None,
            search_coverage: SearchCoverage::Full,
            search_coverage_reason: None,
            ended_at: 200,
            item_count: None,
            items_done: 3,
            items_skipped: None,
            items_brought_before: 0,
            bytes_total: 2048,
            dev_summary: Some("Copy 3 items".to_string()),
            not_transferred: None,
        })
        .expect("finalize");
    assert_eq!(
        outcome,
        FinalizeOutcome {
            rollback_unit_rows: 3,
            search_only_rows: 0,
            awaits_undo: true,
        },
        "finalize reports what the durable rows hold"
    );
    writer.flush_blocking().expect("flush");

    // Read the header back.
    let op = read_operation(store.conn(), &test_op_id("op-1"))
        .expect("read op")
        .expect("present");
    assert_eq!(op.kind, OpKind::Copy);
    assert_eq!(op.initiator, Initiator::User);
    assert_eq!(op.execution_status, ExecutionStatus::Done);
    assert_eq!(op.rollback_state, RollbackState::Rollbackable);
    assert_eq!(op.not_rollbackable_reason, None);
    assert_eq!(op.item_count, 3, "planned total");
    assert_eq!(op.items_done, 3);
    assert_eq!(op.bytes_total, 2048);
    assert_eq!(op.started_at, 100);
    assert_eq!(op.ended_at, Some(200));
    assert_eq!(op.search_coverage, SearchCoverage::Full);
    assert_eq!(op.dev_summary.as_deref(), Some("Copy 3 items"));

    // Read the items back in seq order.
    let items = read_operation_items(store.conn(), &test_op_id("op-1"), 100).expect("read items");
    assert_eq!(items.len(), 3);
    assert_eq!(items[0].seq, 0);
    assert_eq!(items[0].source_name, "Photo.JPG");
    assert_eq!(items[0].entry_type, EntryType::File);
    assert_eq!(items[2].seq, 2, "the created dir is sequenced last");
    assert_eq!(items[2].entry_type, EntryType::Dir);

    // Dir prefixes interned + reconstructable; the two files share one /src dir.
    assert_eq!(
        items[0].source_dir_id, items[1].source_dir_id,
        "shared source dir interned once"
    );
    assert_eq!(
        reconstruct_dir_path(store.conn(), items[0].source_dir_id).expect("path"),
        "/src"
    );
    let dest_dir_id = items[0].dest_dir_id.expect("dest dir");
    assert_eq!(reconstruct_dir_path(store.conn(), dest_dir_id).expect("path"), "/dst");

    // The folded search key is stored (lowercased) alongside the display name.
    let folded: String = store
        .conn()
        .query_row(
            "SELECT source_name_folded FROM operation_items WHERE op_id = 'op-1' AND seq = 0",
            [],
            |row| row.get(0),
        )
        .expect("folded");
    assert_eq!(folded, "photo.jpg", "the leaf name is folded for search");

    writer.shutdown();
}

/// Finalize returns counts split by `row_role`: a trash-shaped op with a
/// top-level rollback unit plus search-only leaves reports both populations
/// separately (the completeness input the capture layer splits its checks on).
#[test]
fn finalize_counts_split_by_row_role() {
    let (_store, writer, _dir) = fresh();
    writer
        .open_operation(OpenOperation {
            op_id: OperationId::from_wire("op-trash"),
            kind: OpKind::Trash,
            archive_subkind: None,
            initiator: Initiator::User,
            source_volume_id: Some(test_volume_id("vol-1")),
            dest_volume_id: None,
            item_count: 1,
            started_at: 10,
            rolls_back_op_id: None,
            execution_status: ExecutionStatus::Running,
        })
        .expect("open");

    let unit = JournalItem {
        seq: 0,
        entry_type: EntryType::Dir,
        row_role: RowRole::RollbackUnit,
        source_volume_id: test_volume_id("vol-1"),
        source_dir: "/home".to_string(),
        source_name: "photos".to_string(),
        dest_volume_id: None,
        dest_dir: None,
        dest_name: None,
        size: None,
        mtime: None,
        outcome: ItemOutcome::Done,
        overwrote: false,
        dest_identity: None,
        tags: None,
        attributes: None,
        source_mtime: None,
    };
    let leaf = |seq: i64, name: &str| JournalItem {
        seq,
        entry_type: EntryType::File,
        row_role: RowRole::SearchOnly,
        source_volume_id: test_volume_id("vol-1"),
        source_dir: "/home/photos".to_string(),
        source_name: name.to_string(),
        dest_volume_id: None,
        dest_dir: None,
        dest_name: None,
        size: Some(1),
        mtime: None,
        outcome: ItemOutcome::Done,
        overwrote: false,
        dest_identity: None,
        tags: None,
        attributes: None,
        source_mtime: None,
    };
    writer
        .record_items(
            &OperationId::from_wire("op-trash"),
            vec![unit, leaf(1, "a.jpg"), leaf(2, "b.jpg")],
        )
        .expect("record");

    let outcome = writer
        .finalize_operation(FinalizeOperation {
            op_id: OperationId::from_wire("op-trash"),
            execution_status: ExecutionStatus::Done,
            rollback_state: RollbackState::Rollbackable,
            not_rollbackable_reason: None,
            archive_subkind: None,
            search_coverage: SearchCoverage::Full,
            search_coverage_reason: None,
            ended_at: 20,
            item_count: None,
            items_done: 1,
            items_skipped: None,
            items_brought_before: 0,
            bytes_total: 0,
            dev_summary: None,
            not_transferred: None,
        })
        .expect("finalize");
    assert_eq!(
        outcome,
        FinalizeOutcome {
            rollback_unit_rows: 1,
            search_only_rows: 2,
            awaits_undo: true,
        }
    );
    writer.shutdown();
}

// ── Rollback reads + state-mutation messages ─────────────────────────────

/// `read_typed_rollback_units` streams `rollback_unit` rows newest-`seq`-first,
/// resolves interned dirs to full paths + real volume ids, EXCLUDES `search_only`
/// leaves, and pages via the `before_seq` cursor without materializing the op.
#[test]
fn rollback_units_page_streams_reverse_and_excludes_search_leaves() {
    let (store, writer, _dir) = fresh();
    writer
        .open_operation(OpenOperation {
            op_id: OperationId::from_wire("op"),
            kind: OpKind::Move,
            archive_subkind: None,
            initiator: Initiator::User,
            source_volume_id: Some(test_volume_id("vol-1")),
            dest_volume_id: Some(test_volume_id("vol-2")),
            item_count: 0,
            started_at: 1,
            rolls_back_op_id: None,
            execution_status: ExecutionStatus::Running,
        })
        .expect("open");
    // Three completed rollback units (seq 0,1,2), one skipped rollback unit,
    // plus one search-only leaf.
    let unit = |seq: i64, name: &str| JournalItem {
        seq,
        entry_type: EntryType::File,
        row_role: RowRole::RollbackUnit,
        source_volume_id: test_volume_id("vol-1"),
        source_dir: "/src".to_string(),
        source_name: name.to_string(),
        dest_volume_id: Some(test_volume_id("vol-2")),
        dest_dir: Some("/dst".to_string()),
        dest_name: Some(name.to_string()),
        size: Some(10),
        mtime: Some(1_700_000_000),
        outcome: ItemOutcome::Done,
        overwrote: false,
        dest_identity: None,
        tags: None,
        attributes: None,
        source_mtime: None,
    };
    let leaf = JournalItem {
        row_role: RowRole::SearchOnly,
        ..unit(3, "inner.txt")
    };
    let skipped = JournalItem {
        outcome: ItemOutcome::Skipped,
        ..unit(4, "untouched.txt")
    };
    writer
        .record_items(
            &OperationId::from_wire("op"),
            vec![unit(0, "a"), unit(1, "b"), unit(2, "c"), leaf, skipped],
        )
        .expect("record");
    writer.flush_blocking().expect("flush");

    let conn = store.conn();
    // First page of 2: newest seq first (2, 1).
    let page1 = read_typed_rollback_units(conn, &test_op_id("op"), i64::MAX, 2).expect("page1");
    assert_eq!(page1.iter().map(|u| u.seq).collect::<Vec<_>>(), vec![2, 1]);
    assert_eq!(page1[0].source_path.as_str(), "/src/c");
    assert_eq!(page1[0].dest_path.as_ref().map(|p| p.as_str()), Some("/dst/c"));
    assert_eq!(page1[0].source_volume_id, test_volume_id("vol-1"));
    assert_eq!(page1[0].dest_volume_id.as_ref(), Some(&test_volume_id("vol-2")));

    // Next page: everything with seq < 1 ⇒ just seq 0. The search-only leaf (seq
    // 3) never appears in any page.
    let cursor = page1.last().expect("last").seq;
    let page2 = read_typed_rollback_units(conn, &test_op_id("op"), cursor, 2).expect("page2");
    assert_eq!(page2.iter().map(|u| u.seq).collect::<Vec<_>>(), vec![0]);
    let all: Vec<_> = read_typed_rollback_units(conn, &test_op_id("op"), i64::MAX, 100)
        .expect("all")
        .into_iter()
        .map(|u| u.seq)
        .collect();
    assert_eq!(
        all,
        vec![2, 1, 0],
        "search-only and non-Done rollback rows are excluded from every page"
    );

    writer.shutdown();
}

/// A copy into `/srv/media` rolls back at `/srv/media`, even when the log already
/// knows a case twin `/srv/Media`. A folded dir identity resolved it to the twin,
/// so on a case-sensitive volume the rollback deleted from (or looked in) a folder
/// the operation never wrote to (#527).
#[test]
fn rollback_unit_keeps_the_exact_spelling_of_a_case_twin_folder() {
    let (store, writer, _dir) = fresh();
    for (op_id, dst_dir) in [("op-upper", "/srv/Media"), ("op-lower", "/srv/media")] {
        writer
            .open_operation(OpenOperation {
                op_id: OperationId::from_wire(op_id),
                kind: OpKind::Copy,
                archive_subkind: None,
                initiator: Initiator::User,
                source_volume_id: Some(test_volume_id("vol-1")),
                dest_volume_id: Some(test_volume_id("vol-1")),
                item_count: 1,
                started_at: 1,
                rolls_back_op_id: None,
                execution_status: ExecutionStatus::Running,
            })
            .expect("open");
        writer
            .record_items(
                &OperationId::from_wire(op_id),
                vec![file_item(0, "/home", "report.pdf", dst_dir)],
            )
            .expect("record");
    }
    writer.flush_blocking().expect("flush");

    let units = read_typed_rollback_units(store.conn(), &test_op_id("op-lower"), i64::MAX, 10).expect("units");
    assert_eq!(units.len(), 1);
    assert_eq!(
        units[0].dest_path.as_ref().map(|p| p.as_str()),
        Some("/srv/media/report.pdf")
    );

    writer.shutdown();
}

/// `set_rollback_state` transitions the two-axis rollback state (+ reason) and
/// acts as a barrier; `set_item_outcomes` flips per-item outcomes by `(op_id, seq)`.
/// These back the rollback engine's rolling_back transitions and the "mark reversed items
/// rolled_back" step.
#[test]
fn set_rollback_state_and_item_outcomes_persist() {
    let (store, writer, _dir) = fresh();
    writer
        .open_operation(OpenOperation {
            op_id: OperationId::from_wire("op"),
            kind: OpKind::Copy,
            archive_subkind: None,
            initiator: Initiator::User,
            source_volume_id: Some(test_volume_id("vol-1")),
            dest_volume_id: Some(test_volume_id("vol-1")),
            item_count: 0,
            started_at: 1,
            rolls_back_op_id: None,
            execution_status: ExecutionStatus::Running,
        })
        .expect("open");
    writer
        .record_items(
            &OperationId::from_wire("op"),
            vec![file_item(0, "/s", "a", "/d"), file_item(1, "/s", "b", "/d")],
        )
        .expect("record");
    writer
        .finalize_operation(FinalizeOperation {
            op_id: OperationId::from_wire("op"),
            execution_status: ExecutionStatus::Done,
            rollback_state: RollbackState::Rollbackable,
            not_rollbackable_reason: None,
            archive_subkind: None,
            search_coverage: SearchCoverage::Full,
            search_coverage_reason: None,
            ended_at: 2,
            item_count: None,
            items_done: 2,
            items_skipped: None,
            items_brought_before: 0,
            bytes_total: 0,
            dev_summary: None,
            not_transferred: None,
        })
        .expect("finalize");

    // Transition to rolling_back, then to partially_rolled_back.
    writer
        .set_rollback_state(&OperationId::from_wire("op"), RollbackState::RollingBack)
        .expect("set rolling_back");
    let op = read_operation(store.conn(), &test_op_id("op"))
        .expect("read")
        .expect("row");
    assert_eq!(op.rollback_state, RollbackState::RollingBack);

    writer
        .set_item_outcomes(
            &OperationId::from_wire("op"),
            vec![
                ItemOutcomeUpdate {
                    seq: 0,
                    outcome: ItemOutcome::RolledBack,
                    skip_reason: None,
                    came_home: None,
                },
                ItemOutcomeUpdate {
                    seq: 1,
                    outcome: ItemOutcome::Skipped,
                    skip_reason: Some(SkipReason::RestoreTargetOccupied),
                    came_home: None,
                },
            ],
        )
        .expect("set outcomes");
    writer
        .set_rollback_state(&OperationId::from_wire("op"), RollbackState::PartiallyRolledBack)
        .expect("set partial");

    let op = read_operation(store.conn(), &test_op_id("op"))
        .expect("read")
        .expect("row");
    assert_eq!(op.rollback_state, RollbackState::PartiallyRolledBack);
    let items = read_operation_items(store.conn(), &test_op_id("op"), 100).expect("items");
    assert_eq!(items[0].outcome, ItemOutcome::RolledBack);
    assert_eq!(items[1].outcome, ItemOutcome::Skipped);
    // The skip's reason rides along; a reversed item has none to report.
    assert_eq!(items[0].rollback_skip_reason, None);
    assert_eq!(items[1].rollback_skip_reason, Some(SkipReason::RestoreTargetOccupied));

    // A retry that reverses the skipped item must clear the stale reason: the column
    // never explains an outcome that no longer holds.
    writer
        .set_item_outcomes(
            &OperationId::from_wire("op"),
            vec![ItemOutcomeUpdate {
                seq: 1,
                outcome: ItemOutcome::RolledBack,
                skip_reason: None,
                came_home: None,
            }],
        )
        .expect("set outcomes on retry");
    let items = read_operation_items(store.conn(), &test_op_id("op"), 100).expect("items");
    assert_eq!(items[1].outcome, ItemOutcome::RolledBack);
    assert_eq!(
        items[1].rollback_skip_reason, None,
        "reversing an item clears the reason a previous attempt recorded"
    );

    writer.shutdown();
}

/// `ops_in_rolling_back` returns exactly the ops left mid-rollback (the reconcile
/// input), and `read_inverse_op` finds the op reversing a given original by its
/// `rolls_back_op_id` link.
#[test]
fn reconcile_reads_find_rolling_back_ops_and_their_inverse() {
    let (store, writer, _dir) = fresh();
    let open = |op_id: &str, rolls_back: Option<String>| OpenOperation {
        op_id: OperationId::from_wire(op_id),
        kind: OpKind::Copy,
        archive_subkind: None,
        initiator: Initiator::User,
        source_volume_id: Some(test_volume_id("vol-1")),
        dest_volume_id: Some(test_volume_id("vol-1")),
        item_count: 0,
        started_at: 1,
        rolls_back_op_id: rolls_back.map(OperationId::from_wire),
        execution_status: ExecutionStatus::Running,
    };
    writer.open_operation(open("orig", None)).expect("open orig");
    writer
        .open_operation(open("inv", Some("orig".to_string())))
        .expect("open inv");
    // Leave `orig` mid-rollback; `inv` is the (unfinalized) inverse.
    writer
        .set_rollback_state(&OperationId::from_wire("orig"), RollbackState::RollingBack)
        .expect("set");

    let rolling: Vec<_> = ops_in_rolling_back(store.conn())
        .expect("rolling")
        .into_iter()
        .map(|o| o.op_id)
        .collect();
    assert_eq!(rolling, vec!["orig".to_string()], "only the mid-rollback op");
    let inverse = read_inverse_op(store.conn(), &test_op_id("orig"))
        .expect("inverse")
        .expect("present");
    assert_eq!(inverse.op_id, "inv");
    assert!(
        read_inverse_op(store.conn(), &test_op_id("never-rolled-back"))
            .expect("none")
            .is_none(),
        "no inverse ⇒ None"
    );

    writer.shutdown();
}

/// The node a trashed item landed as reads back exactly, an inode past `i64::MAX`
/// included (SQLite's integers are signed, so the column holds it bit-cast).
#[test]
fn a_recorded_dest_identity_round_trips_through_the_journal() {
    use cmdr_fs::volume::NodeIdentity;

    let (store, writer, _dir) = fresh();
    writer
        .open_operation(OpenOperation {
            op_id: OperationId::from_wire("op"),
            kind: OpKind::Trash,
            archive_subkind: None,
            initiator: Initiator::User,
            source_volume_id: Some(test_volume_id("vol-1")),
            dest_volume_id: None,
            item_count: 2,
            started_at: 1,
            rolls_back_op_id: None,
            execution_status: ExecutionStatus::Running,
        })
        .expect("open");
    let landed = NodeIdentity {
        inode: u64::MAX - 7,
        birth_nanos: 1_792_523_387_123_456_789,
    };
    let trashed = JournalItem {
        dest_identity: Some(landed),
        tags: None,
        attributes: None,
        source_mtime: None,
        ..file_item(0, "/work", "a.pdf", "/.Trash")
    };
    writer
        .record_items(
            &OperationId::from_wire("op"),
            vec![trashed, file_item(1, "/work", "b.pdf", "/.Trash")],
        )
        .expect("record");
    writer.flush_blocking().expect("flush");

    let units = read_typed_rollback_units(store.conn(), &test_op_id("op"), i64::MAX, 10).expect("units");
    let identities: Vec<_> = units.iter().map(|u| (u.seq, u.dest_identity)).collect();
    assert_eq!(identities, vec![(1, None), (0, Some(landed))]);
}

/// An attributes change's values go in as typed values and come back the same, and a
/// column someone damaged reads as no change at all, so the undo never acts on a guess.
#[test]
fn an_attributes_change_round_trips_and_a_damaged_one_reads_as_none() {
    use cmdr_fs::metadata::{AttributeValues, AttributesChange, DosAttributes, UserFlags};

    let (store, writer, _dir) = fresh();
    writer
        .open_operation(OpenOperation {
            op_id: OperationId::from_wire("op"),
            kind: OpKind::Attributes,
            archive_subkind: None,
            initiator: Initiator::User,
            source_volume_id: Some(test_volume_id("vol-1")),
            dest_volume_id: None,
            item_count: 2,
            started_at: 1,
            rolls_back_op_id: None,
            execution_status: ExecutionStatus::Running,
        })
        .expect("open");
    let change = AttributesChange {
        before: AttributeValues {
            mode: Some(0o644),
            flags: UserFlags::LOCKED,
            dos: DosAttributes::NONE,
        },
        after: AttributeValues {
            mode: Some(0o604),
            flags: UserFlags::LOCKED,
            dos: DosAttributes::NONE,
        },
    };
    let changed = |seq: i64, name: &str| JournalItem {
        dest_volume_id: None,
        dest_dir: None,
        dest_name: None,
        attributes: Some(change),
        ..file_item(seq, "/work", name, "/unused")
    };
    writer
        .record_items(
            &OperationId::from_wire("op"),
            vec![changed(0, "a.txt"), changed(1, "b.txt")],
        )
        .expect("record");
    writer.flush_blocking().expect("flush");

    let stored: String = store
        .conn()
        .query_row("SELECT attrs_after FROM operation_items WHERE seq = 0", [], |row| {
            row.get(0)
        })
        .expect("the column");
    assert_eq!(
        stored, r#"{"mode":388,"flags":["locked"],"dos":[]}"#,
        "sqlite3 reads it as is"
    );
    store
        .conn()
        .execute(
            "UPDATE operation_items SET attrs_after = '{\"mode\":388}' WHERE seq = 1",
            [],
        )
        .expect("damage one row");

    let units = read_typed_rollback_units(store.conn(), &test_op_id("op"), i64::MAX, 10).expect("units");
    let read: Vec<_> = units.iter().map(|u| (u.seq, u.attributes)).collect();
    assert_eq!(read, vec![(1, None), (0, Some(change))]);
}

fn open_copy(writer: &OperationLogWriter, op_id: &str) {
    writer
        .open_operation(OpenOperation {
            op_id: OperationId::from_wire(op_id),
            kind: OpKind::Copy,
            archive_subkind: None,
            initiator: Initiator::User,
            source_volume_id: Some(test_volume_id("vol-1")),
            dest_volume_id: Some(test_volume_id("vol-1")),
            item_count: 0,
            started_at: 100,
            rolls_back_op_id: None,
            execution_status: ExecutionStatus::Running,
        })
        .expect("open");
}

fn finalize_done(writer: &OperationLogWriter, op_id: &str) -> FinalizeOutcome {
    writer
        .finalize_operation(FinalizeOperation {
            op_id: OperationId::from_wire(op_id),
            execution_status: ExecutionStatus::Done,
            rollback_state: RollbackState::Rollbackable,
            not_rollbackable_reason: None,
            archive_subkind: None,
            search_coverage: SearchCoverage::Full,
            search_coverage_reason: None,
            ended_at: 200,
            item_count: None,
            items_done: 0,
            items_skipped: None,
            items_brought_before: 0,
            bytes_total: 0,
            dev_summary: None,
            not_transferred: None,
        })
        .expect("finalize")
}

/// Far more batches than the channel holds all land, in order: under
/// backpressure a caller waits, ❌ never drops a row. (Pins what any other way of
/// running the writer, like the browser build's inline one, must keep.)
#[test]
fn batches_past_the_channel_capacity_all_land_in_order() {
    let (_store, writer, dir) = fresh();
    open_copy(&writer, "op-many");
    let batches = CHANNEL_CAPACITY * 3;
    for seq in 0..batches {
        writer
            .record_items(
                &OperationId::from_wire("op-many"),
                vec![file_item(seq as i64, "/src", &format!("f{seq}"), "/dst")],
            )
            .expect("record");
    }
    // Finalize is the barrier: every earlier record is committed when it answers.
    let outcome = finalize_done(&writer, "op-many");
    assert_eq!(outcome.rollback_unit_rows, batches as u64);

    let conn = crate::store::open_read_connection(&operation_log_db_path(dir.path())).expect("read conn");
    let items = read_operation_items(&conn, &test_op_id("op-many"), u32::MAX).expect("items");
    let seqs: Vec<i64> = items.iter().map(|i| i.seq).collect();
    assert_eq!(seqs, (0..batches as i64).collect::<Vec<_>>());
}

/// Another program can hold the history's write lock for a moment (a database browser saving, a
/// second `sqlite3`). The batch waits for it, up to the busy timeout. A transaction that starts by
/// READING can't: SQLite refuses its first write at once, and every row in the batch was dropped.
#[test]
fn a_batch_waits_for_another_program_to_let_go_of_the_history() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = operation_log_db_path(dir.path());
    let writer = OperationLogWriter::spawn(&path).expect("spawn writer");
    open_copy(&writer, "op");
    writer.flush_blocking().expect("flush");

    let other = cmdr_fs::sqlite_util::open(&path).expect("the other program");
    other.execute_batch("BEGIN IMMEDIATE").expect("it takes the lock");
    writer
        .record_items(
            &OperationId::from_wire("op"),
            vec![
                file_item(0, "/src", "a.txt", "/dst"),
                file_item(1, "/src", "b.txt", "/dst"),
            ],
        )
        .expect("record");
    let letting_go = thread::spawn(move || {
        // allowed-test-sleep: how long the other program holds the lock IS the subject
        thread::sleep(std::time::Duration::from_millis(100));
        other.execute_batch("COMMIT").expect("it lets go");
    });

    assert_eq!(finalize_done(&writer, "op").rollback_unit_rows, 2);
    letting_go.join().expect("the other program");
}
