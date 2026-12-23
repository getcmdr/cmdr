//! How an archive edit is journaled: a compress, a copy into a zip, and a move out of one share
//! `OpKind::ArchiveEdit`, so their drivers say which it is and what it packed, which the
//! generic pipeline can't derive.

use cmdr_fs::app_path::AppPath;
use cmdr_operation_log::capture::FinalizeInputs;
use cmdr_operation_log::types::{
    ArchiveSubkind, EntryType, ExecutionStatus, Initiator, ItemOutcome, OpKind, OperationId, RowRole,
};
use cmdr_operation_log::writer::{JournalItem, OpenOperation};

use super::{OpScope, journal_finalize, journal_record_items, journal_split_app, now_secs};

/// What a fresh compress packed, for its header's aggregates: every entry it
/// planned (files and folders), how many it wrote, and the uncompressed source
/// bytes. The status cache can't answer this at finalize, because both finishing
/// phases clear their totals.
#[derive(Debug, Clone, Copy)]
pub(crate) struct PackedTotals {
    pub entries: u64,
    pub entries_done: u64,
    pub source_bytes: u64,
}

/// Finalize an `archive_edit` op, carrying the driver-supplied subkind + net-new
/// flag into eligibility. `packed` is a compress's tally; an in-ZIP edit passes
/// `None` and keeps its open-time header.
pub(crate) fn finalize_archive_op(
    scope: &OpScope,
    subkind: ArchiveSubkind,
    net_new: bool,
    execution_status: ExecutionStatus,
    packed: Option<PackedTotals>,
) {
    // A compress that stopped before its plan finished has no entry total yet;
    // `None` keeps the open-time count (its top-level sources).
    let item_count = packed.map(|totals| totals.entries).filter(|entries| *entries > 0);
    journal_finalize(
        scope,
        FinalizeInputs {
            execution_status,
            kind: OpKind::ArchiveEdit,
            archive_subkind: Some(subkind),
            net_new,
            ended_at: now_secs(),
            item_count,
            items_done: packed.map_or(0, |totals| totals.entries_done),
            bytes_total: packed.map_or(0, |totals| totals.source_bytes),
            dev_summary: None,
        },
    );
}

/// The journaling facts an archive-edit driver supplies that the generic pipeline
/// can't derive: the `archive_edit` subkind (compress vs zip-inner edit — both
/// cross IPC as `ArchiveEdit`), whether the archive was net-new (for
/// compress rollback eligibility), and the provenance. Threaded from the command
/// down into the archive-copy-into deferred, where open + finalize bracket the op.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ArchiveProvenance {
    pub subkind: ArchiveSubkind,
    /// Compress only: did the archive not exist before (vs overwriting a prior
    /// archive)? Ignored for `Edit`/`Extract`.
    pub net_new: bool,
    pub initiator: Initiator,
}

impl ArchiveProvenance {
    /// A plain copy/move INTO an existing archive: a zip-inner edit, not
    /// rollbackable in v1 (`ZipEditUnsupported`).
    pub(crate) fn edit(initiator: Initiator) -> Self {
        Self {
            subkind: ArchiveSubkind::Edit,
            net_new: false,
            initiator,
        }
    }
}

/// Open an archive-edit managed op in the journal. Unlike [`super::open_local_op`] this
/// records the parent (archive) volume, which may be remote (SMB / MTP). The
/// op opens `not_rollbackable` until [`finalize_archive_op`] computes eligibility
/// from the subkind + net-new flag.
pub(crate) fn open_archive_op(
    scope: &OpScope,
    op_id: &OperationId,
    subkind: ArchiveSubkind,
    initiator: Initiator,
    parent_volume_id: &str,
) {
    open_archive_op_between(scope, op_id, subkind, initiator, parent_volume_id, parent_volume_id, 0);
}

/// Open a fresh compress in the journal: the sources live on `source_volume_id`
/// and the archive lands on `parent_volume_id`, which are different volumes for a
/// Mac-to-phone compress. `item_count` is the provisional top-level source count;
/// [`finalize_archive_op`] refines it to what was packed.
pub(crate) fn open_compress_op(
    scope: &OpScope,
    op_id: &OperationId,
    initiator: Initiator,
    source_volume_id: &str,
    parent_volume_id: &str,
    item_count: u64,
) {
    open_archive_op_between(
        scope,
        op_id,
        ArchiveSubkind::Compress,
        initiator,
        source_volume_id,
        parent_volume_id,
        item_count,
    );
}

pub(crate) fn open_archive_op_between(
    scope: &OpScope,
    op_id: &OperationId,
    subkind: ArchiveSubkind,
    initiator: Initiator,
    source_volume_id: &str,
    dest_volume_id: &str,
    item_count: u64,
) {
    scope.open_journal(OpenOperation {
        op_id: op_id.clone(),
        kind: OpKind::ArchiveEdit,
        archive_subkind: Some(subkind),
        initiator,
        source_volume_id: Some(source_volume_id.to_string()),
        dest_volume_id: Some(dest_volume_id.to_string()),
        item_count,
        started_at: now_secs(),
        rolls_back_op_id: None,
        execution_status: ExecutionStatus::Running,
    });
}

/// Record the archive a compress created as the single `rollback_unit` item: the
/// compress rollback deletes THIS archive if it's still net-new and unchanged
/// (the `size`/`mtime` snapshot is the drift check). The archive lives
/// on `parent_volume_id` (may be remote); `overwrote` is `!net_new`.
pub(crate) fn record_compress_archive(
    scope: &OpScope,
    parent_volume_id: &str,
    archive: &AppPath,
    size: Option<i64>,
    mtime: Option<i64>,
    net_new: bool,
) {
    let (dir, name) = journal_split_app(archive);
    journal_record_items(
        scope,
        vec![JournalItem {
            seq: 0,
            entry_type: EntryType::File,
            row_role: RowRole::RollbackUnit,
            source_volume_id: parent_volume_id.to_string(),
            source_dir: dir.clone(),
            source_name: name.clone(),
            dest_volume_id: Some(parent_volume_id.to_string()),
            dest_dir: Some(dir),
            dest_name: Some(name),
            size,
            mtime,
            source_mtime: None,
            outcome: ItemOutcome::Done,
            overwrote: !net_new,
            dest_identity: None,
            tags: None,
            attributes: None,
        }],
    );
}
