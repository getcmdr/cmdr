//! Journaling glue for the write pipeline: brackets an op with the operation-log
//! open/finalize and builds per-item `JournalItem`s at the record points.
//!
//! Each operation's journal lives in its scope ([`OpScope`]), opened once from
//! the engine's `OperationLog` and fixed for the operation's life, so an
//! operation is wholly journaled or wholly not. Every function no-ops for an
//! operation that opened with nothing to journal to (or never opened), and never
//! fails the operation.

use std::collections::HashMap;
use std::fs::Metadata;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::volume::{DEFAULT_VOLUME_ID, NodeIdentity, VolumeId};
use cmdr_operation_log::capture::FinalizeInputs;
use cmdr_operation_log::types::RowRole;
use cmdr_operation_log::types::{
    ArchiveSubkind, EntryType, ExecutionStatus, Initiator, ItemOutcome, NotRollbackableReason, OpKind, OperationId,
};
use cmdr_operation_log::writer::{JournalItem, OpenOperation};

use super::endings::{Endings, HeaderCounts, ItemEnding};
use super::scope::OpScope;
use super::state::WriteOperationState;
use super::trash_landing::TrashLanding;
use super::types::{WriteOperationError, WriteOperationType};
use cmdr_operation_log::types::{SearchCoverage, SearchCoverageReason};

/// The rows of a volume copy or a cross-volume move, a source at a time.
#[path = "journal_volume_transfer.rs"]
mod volume_transfer;
pub(super) use volume_transfer::{record_moved_empty_folder, record_volume_transfer_source};
/// A rollback that was part of a cancel.
#[path = "journal_own_rollback.rs"]
mod own_rollback;
pub(super) use own_rollback::{
    record_originals_left, record_own_rollback, record_own_rollback_on, record_undated_originals_left,
};
/// Where a transfer's folders really are.
#[path = "journal_ways.rs"]
mod ways;
pub(super) use ways::{record_local_ways, record_ways};
/// Which original each landed file came from.
#[path = "journal_landed_from.rs"]
mod landed_from;
pub(super) use landed_from::{LandedFrom, TransferRoots};

/// Record item rows for the scope's operation (buffered and batched by the journal).
fn journal_record_items(scope: &OpScope, items: Vec<JournalItem>) {
    if let Some(journal) = scope.journal() {
        journal.record_items(items);
    }
}

/// Downgrade the scope's operation's search coverage (worst wins).
pub(super) fn note_coverage(scope: &OpScope, coverage: SearchCoverage, reason: Option<SearchCoverageReason>) {
    if let Some(journal) = scope.journal() {
        journal.note_coverage(coverage, reason);
    }
}

/// Finalize the scope's operation. The row counts it returns feed the
/// completeness check, which runs inside `cmdr_operation_log::capture::finalize`
/// where they're produced, so nothing here reads them.
fn journal_finalize(scope: &OpScope, inputs: FinalizeInputs) {
    if let Some(journal) = scope.journal() {
        // The row counts feed the completeness check inside `capture::finalize`; these wrappers only pick the kind.
        let _ = journal.clone().finalize(inputs);
    }
}

/// The folder and name an edited file's journal entry stores, split as every volume row's are.
pub(super) fn edited_file_place(path: &AppPath) -> (String, String) {
    journal_split_app(path)
}

/// Map the pipeline's op type to the journal taxonomy (1:1). The `archive_edit`
/// subkind + net-new flag are supplied separately by the compress/zip driver
/// which the journal can't derive here. `None` for a `Sync`, which journals no
/// row of its own: each part of it journals as the operation it is
/// (`sync/journal_groups.rs`).
pub(super) fn op_kind_of(t: WriteOperationType) -> Option<OpKind> {
    Some(match t {
        WriteOperationType::Copy => OpKind::Copy,
        WriteOperationType::Move => OpKind::Move,
        WriteOperationType::Delete => OpKind::Delete,
        WriteOperationType::Trash => OpKind::Trash,
        WriteOperationType::Rename => OpKind::Rename,
        WriteOperationType::CreateFolder => OpKind::CreateFolder,
        WriteOperationType::CreateFile => OpKind::CreateFile,
        WriteOperationType::ArchiveEdit | WriteOperationType::Compress => OpKind::ArchiveEdit,
        WriteOperationType::Tag => OpKind::Tag,
        WriteOperationType::Attributes => OpKind::Attributes,
        WriteOperationType::Edit => OpKind::Edit,
        WriteOperationType::Sync => return None,
    })
}

/// Map a write op's terminal `Result` error into the journal's `ExecutionStatus`:
/// `None` (success) ⇒ `Done`, a `Cancelled` error ⇒ `Canceled`, anything else ⇒
/// `Failed`. A failed / canceled op still finalizes and stays rollbackable for
/// what it reached. The caller passes `result.as_ref().err()` (or, for a
/// `WriteFailure`, `.map(|f| &f.error)`).
pub(super) fn execution_status_from_error(err: Option<&WriteOperationError>) -> ExecutionStatus {
    match err {
        None => ExecutionStatus::Done,
        Some(WriteOperationError::Cancelled { .. }) => ExecutionStatus::Canceled,
        Some(_) => ExecutionStatus::Failed,
    }
}

/// Seconds since the Unix epoch — the journal's opaque clock (the store owns no
/// clock, so callers supply the time).
pub(super) fn now_secs() -> i64 {
    crate::rt::wall_now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// The mtime of `meta` in whole seconds since the epoch, or `None` if the
/// platform can't report it.
pub(super) fn mtime_secs(meta: &Metadata) -> Option<i64> {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
}

#[path = "journal_split.rs"]
mod split;
use split::{journal_split, journal_split_app};

/// What a compress packed, for its undo.
#[path = "journal_originals.rs"]
mod originals;
pub(super) use originals::record_packed_originals;

/// A metadata edit's rows, recorded a chunk ahead of its writes.
#[path = "journal_in_place.rs"]
mod in_place;
pub(crate) use in_place::{INTENDED_CHUNK, InPlaceChange, IntendedWrites, in_place_row};

/// The archive edits' own open and finalize, a compress included.
#[path = "journal_archive.rs"]
mod archive;
pub(crate) use archive::ArchiveProvenance;
pub(super) use archive::{
    finalize_archive_op, open_archive_op, open_archive_op_between, open_compress_op, record_compress_archive,
};

/// Open a local-FS managed op in the journal (header only; the schema opens it
/// `not_rollbackable` until finalize computes eligibility). `item_count` is the
/// provisional planned total (the top-level source count, known before the scan);
/// `finalize_op_recorded` refines it to what the engine counted. `dest_volume_id` is `Some("root")`
/// for a local copy/move (the destination is on the local FS) and `None` for a
/// delete/trash (no destination volume).
pub(super) fn open_local_op(
    scope: &OpScope,
    op_id: &OperationId,
    kind: OpKind,
    initiator: Initiator,
    item_count: u64,
    dest_volume_id: Option<&VolumeId>,
) {
    scope.open_journal(OpenOperation {
        op_id: op_id.clone(),
        kind,
        archive_subkind: None,
        initiator,
        source_volume_id: Some(scope.local_header_ids().0.clone()),
        // A both-local transfer between two volumes names its destination's.
        dest_volume_id: dest_volume_id.map(|id| match id.as_str() {
            DEFAULT_VOLUME_ID => scope.local_header_ids().1.clone(),
            _ => id.clone(),
        }),
        item_count,
        started_at: now_secs(),
        rolls_back_op_id: None,
        execution_status: ExecutionStatus::Running,
    });
}

/// Open a volume (SMB / MTP / local) managed op in the journal, carrying the REAL
/// source and dest volume ids — the volume-aware sibling of [`open_local_op`],
/// which bakes in `"root"`. A same-volume move passes the one id as both.
pub(super) fn open_volume_op(
    scope: &OpScope,
    op_id: &OperationId,
    kind: OpKind,
    initiator: Initiator,
    source_volume_id: &VolumeId,
    dest_volume_id: Option<&VolumeId>,
    item_count: u64,
) {
    scope.open_journal(OpenOperation {
        op_id: op_id.clone(),
        kind,
        archive_subkind: None,
        initiator,
        source_volume_id: Some(source_volume_id.clone()),
        dest_volume_id: dest_volume_id.cloned(),
        item_count,
        started_at: now_secs(),
        rolls_back_op_id: None,
        execution_status: ExecutionStatus::Running,
    });
}

/// Record one local `rollback_unit` row: a copied / cross-FS-moved file (with a
/// dest), a deleted file (no dest), or a renamed / same-FS-moved top-level item.
/// `landed` is the node the item landed as at `dest`
/// ([`landed_node`](super::journal_landed::landed_node)), `None`
/// where there's no dest or the caller can't vouch for one. `source_mtime` is the
/// original's own date, for a copy's undo. `seq` is assigned by the journal in recording
/// order.
#[allow(clippy::too_many_arguments, reason = "the natural fields of a journal row")]
pub(super) fn record_local_leaf(
    scope: &OpScope,
    entry_type: EntryType,
    source: &Path,
    dest: Option<&Path>,
    size: Option<i64>,
    mtime: Option<i64>,
    source_mtime: Option<i64>,
    overwrote: bool,
    outcome: ItemOutcome,
    landed: Option<NodeIdentity>,
) {
    record_row(
        scope,
        entry_type,
        RowRole::RollbackUnit,
        scope.local_ids_for(source, dest).0,
        source,
        dest.map(|d| (scope.local_ids_for(source, Some(d)).1, d)),
        size,
        mtime,
        source_mtime,
        overwrote,
        outcome,
        landed,
    );
}

/// Record the `rollback_unit` row of one top-level item the OS moved to the Trash, with its in-Trash location
/// as the dest. Without one there's no way back, so the op is noted not rollbackable (#1737), with the reason
/// `landing` gives.
///
/// Also records WHICH node landed there, read with one `lstat` right after the trash, so an undo moves back only
/// that node: the Trash hands a freed name to the next item trashed under it (`cmdr-operation-log` DETAILS § "A
/// trashed item must still be the one trashed"). A stat that fails here records no identity, and the undo keeps the
/// checks a row from before identities gets.
pub(super) fn record_trashed(
    scope: &OpScope,
    entry_type: EntryType,
    source: &Path,
    landing: &TrashLanding,
    size: Option<i64>,
    mtime: Option<i64>,
) {
    match landing {
        TrashLanding::At(_) => {}
        TrashLanding::Unreported => note_not_rollbackable(scope, NotRollbackableReason::TrashLocationUnknown),
        TrashLanding::MayBeDeleted => note_not_rollbackable(scope, NotRollbackableReason::MayBeDeletedForGood),
    }
    let in_trash = landing.path();
    let dest_identity = in_trash
        .and_then(|path| Some((path, cmdr_fs::disk::symlink_metadata(path).ok()?)))
        .and_then(|(path, metadata)| NodeIdentity::of_at(&metadata, path));
    // Under the op's own volume, as the header names it: `root` on a Mac, Windows' `D:` drive (#1433).
    record_row(
        scope,
        entry_type,
        RowRole::RollbackUnit,
        scope.local_ids_for(source, in_trash).0,
        source,
        in_trash.map(|d| (scope.local_ids_for(source, Some(d)).1, d)),
        size,
        mtime,
        None,
        false,
        ItemOutcome::Done,
        dest_identity,
    );
}

/// Record one `rollback_unit` row on a real (SMB / MTP / local) volume: the
/// volume-aware sibling of [`record_local_leaf`]. `source` lives on
/// `source_volume_id`; `dest` bundles the destination volume id + path (they may
/// differ from the source on a cross-volume copy / move). The local helpers bake
/// in `"root"`; the volume paths must pass the REAL ids so a volume op's rows
/// never journal under `"root"` (the honesty invariant — a wrong volume id would
/// corrupt history silently). Each end splits by the app path's own `/`
/// (`journal_split_app`), so a POSIX server's `a\b.txt` journals as the ONE name the
/// operation touched on Windows too, ❌ never `a` + `b.txt` under the folder, a different
/// file an undo would act on (#1381).
#[allow(clippy::too_many_arguments, reason = "the natural fields of a journal row")]
pub(super) fn record_volume_leaf(
    scope: &OpScope,
    entry_type: EntryType,
    source_volume_id: &VolumeId,
    source: &AppPath,
    dest: Option<(&VolumeId, &AppPath)>,
    size: Option<i64>,
    mtime: Option<i64>,
    overwrote: bool,
    outcome: ItemOutcome,
) {
    record_split_row(
        scope,
        entry_type,
        RowRole::RollbackUnit,
        source_volume_id,
        journal_split_app(source),
        dest.map(|(vol, d)| (vol, journal_split_app(d))),
        size,
        mtime,
        None,
        overwrote,
        outcome,
        None,
    );
}

/// Record one `search_only` row (a leaf beneath a trashed / same-FS-moved
/// top-level unit — searchable but never a reversal unit).
/// Volume-aware: `source_volume_id` and the optional `dest` volume carry the real
/// ids (the local callers pass `"root"`).
#[allow(clippy::too_many_arguments, reason = "the natural fields of a journal row")]
pub(super) fn record_search_leaf(
    scope: &OpScope,
    entry_type: EntryType,
    source_volume_id: &VolumeId,
    source: &Path,
    dest: Option<(&VolumeId, &Path)>,
    size: Option<i64>,
    mtime: Option<i64>,
) {
    record_row(
        scope,
        entry_type,
        RowRole::SearchOnly,
        source_volume_id,
        source,
        dest,
        size,
        mtime,
        None,
        false,
        ItemOutcome::Done,
        None,
    );
}

/// [`record_search_leaf`] for a volume's leaf held as an app path, split by the app path
/// (a POSIX server's `a\b.txt` is one name on every host), as [`record_volume_leaf`] splits.
pub(super) fn record_volume_search_leaf(
    scope: &OpScope,
    entry_type: EntryType,
    source_volume_id: &VolumeId,
    source: &AppPath,
    dest: Option<(&VolumeId, &AppPath)>,
    size: Option<i64>,
    mtime: Option<i64>,
) {
    record_split_row(
        scope,
        entry_type,
        RowRole::SearchOnly,
        source_volume_id,
        journal_split_app(source),
        dest.map(|(vol, d)| (vol, journal_split_app(d))),
        size,
        mtime,
        None,
        false,
        ItemOutcome::Done,
        None,
    );
}

/// The shared record core: split the source (and optional dest) into interned dir
/// prefix + leaf name, carry the explicit volume ids, and hand one [`JournalItem`]
/// to the writer. `seq` is assigned by the journal in recording order.
#[allow(clippy::too_many_arguments, reason = "the natural fields of a journal row")]
fn record_row(
    scope: &OpScope,
    entry_type: EntryType,
    row_role: RowRole,
    source_volume_id: &VolumeId,
    source: &Path,
    dest: Option<(&VolumeId, &Path)>,
    size: Option<i64>,
    mtime: Option<i64>,
    source_mtime: Option<i64>,
    overwrote: bool,
    outcome: ItemOutcome,
    dest_identity: Option<NodeIdentity>,
) {
    record_split_row(
        scope,
        entry_type,
        row_role,
        source_volume_id,
        journal_split(source),
        dest.map(|(vol, d)| (vol, journal_split(d))),
        size,
        mtime,
        source_mtime,
        overwrote,
        outcome,
        dest_identity,
    );
}

/// [`record_row`] with each end already split into its (folder text, name).
#[allow(clippy::too_many_arguments, reason = "the natural fields of a journal row")]
fn record_split_row(
    scope: &OpScope,
    entry_type: EntryType,
    row_role: RowRole,
    source_volume_id: &VolumeId,
    (source_dir, source_name): (String, String),
    dest: Option<(&VolumeId, (String, String))>,
    size: Option<i64>,
    mtime: Option<i64>,
    source_mtime: Option<i64>,
    overwrote: bool,
    outcome: ItemOutcome,
    dest_identity: Option<NodeIdentity>,
) {
    let (dest_volume_id, dest_dir, dest_name) = match dest {
        Some((vol, (dd, dn))) => (Some(vol.clone()), Some(dd), Some(dn)),
        None => (None, None, None),
    };
    journal_record_items(
        scope,
        vec![JournalItem {
            seq: 0,
            entry_type,
            row_role,
            source_volume_id: source_volume_id.clone(),
            source_dir,
            source_name,
            dest_volume_id,
            dest_dir,
            dest_name,
            size,
            mtime,
            source_mtime,
            outcome,
            overwrote,
            dest_identity,
            tags: None,
            attributes: None,
        }],
    );
}

/// Record the directories a copy created as first-class `dir` rows. Called after
/// the leaf files are recorded, so the dir rows land AFTER their
/// contents in `seq`; the rollback removes files before their dirs. The
/// created path is both source and dest (a copy's rollback removes the dest dir
/// when empty; search matches its name).
pub(super) fn record_created_dirs(scope: &OpScope, dirs: &[PathBuf]) {
    for dir in dirs {
        let volume_id = scope.local_ids_for(dir, Some(dir)).1;
        record_row(
            scope,
            EntryType::Dir,
            RowRole::RollbackUnit,
            volume_id,
            dir,
            Some((volume_id, dir)),
            None,
            None,
            None,
            false,
            ItemOutcome::Done,
            None,
        );
    }
}

/// The volume-aware sibling of [`record_created_dirs`]: the created dirs live on
/// the destination volume `dest_volume_id` (may be SMB / MTP). Both the source
/// and dest of each row are the created path on that volume, as the walk joined
/// it.
pub(super) fn record_created_dirs_on(scope: &OpScope, dest_volume_id: &VolumeId, dirs: &[AppPathBuf]) {
    for dir in dirs {
        record_split_row(
            scope,
            EntryType::Dir,
            RowRole::RollbackUnit,
            dest_volume_id,
            journal_split_app(dir),
            Some((dest_volume_id, journal_split_app(dir))),
            None,
            None,
            None,
            false,
            ItemOutcome::Done,
            None,
        );
    }
}

/// Journal the terminal state of a `run_instant` create (mkdir / mkfile) on
/// volume `volume_id` (`"root"` for the local drive). On success the created path
/// is a net-new item (source == dest, so the rollback removes it if still
/// empty/unchanged); on failure the op finalizes `failed` with no item, by what `waited`, the op's own
/// state's record, knows ([`finalize_refused_item`]). The
/// matching open call must have opened on the same `scope`.
pub(super) fn journal_instant_create(
    scope: &OpScope,
    kind: OpKind,
    entry_type: EntryType,
    volume_id: &VolumeId,
    created: Option<&AppPath>,
    waited: &Endings,
) {
    match created {
        Some(path) => {
            record_volume_leaf(
                scope,
                entry_type,
                volume_id,
                path,
                Some((volume_id, path)),
                None,
                None,
                false,
                ItemOutcome::Done,
            );
            finalize_one_item(scope, kind, Some(ItemEnding::landed(0)));
        }
        None => finalize_refused_item(scope, kind, waited),
    }
}

/// Rule this op out of rollback with a typed reason the item rows can't carry —
/// the driver saw something `compute_eligibility` can't derive. Today: a
/// directory MERGE (its one row names a destination that also holds files the op
/// never touched, so reversing it would carry them away) and a cross-FS move
/// whose phase-3 conflict resolution landed the files somewhere other than the
/// destinations phase 2 journaled. No-ops when no journal is installed.
pub(super) fn note_not_rollbackable(scope: &OpScope, reason: NotRollbackableReason) {
    if let Some(journal) = scope.journal() {
        journal.note_not_rollbackable(reason);
    }
}

/// The scope's operation stages: from here on its rows name places its files haven't reached, so
/// the log keeps them in memory, and a crash leaves no row for a file that never arrived.
pub(super) fn hold_rows(scope: &OpScope) {
    if let Some(journal) = scope.journal() {
        journal.hold_rows();
    }
}

/// The staged files are where their rows say, so the log may have the rows.
pub(super) fn release_rows(scope: &OpScope) {
    if let Some(journal) = scope.journal() {
        journal.release_rows();
    }
}

/// A source whose rows [`retract_sources`] takes back.
pub(super) struct Unlanded<'a> {
    pub(super) source: &'a Path,
    /// Phase 2 staged something for it, so rows MUST have been recorded.
    pub(super) staged_rows: bool,
}

/// Take back the rows this op recorded for `unlanded` and everything under them, for a staged move
/// that left them alone: those rows name destinations under `final_dest` the move never reached.
/// A retraction that took none for a source with staged rows matched nothing, and the rows are
/// still there. `true` only when every row is surely gone (also with no journal installed);
/// `false` when the log couldn't say or took none it should have, and the caller then voids the op
/// as it always did.
pub(super) fn retract_sources(scope: &OpScope, unlanded: &[Unlanded<'_>], final_dest: &Path) -> bool {
    let Some(journal) = scope.journal() else { return true };
    // One call per volume: a move's sources share one, bar a drive mounted inside another's folder.
    let mut by_volume: HashMap<&VolumeId, Vec<&Unlanded<'_>>> = HashMap::new();
    for item in unlanded {
        let (volume, _) = scope.local_ids_for(item.source, Some(final_dest));
        by_volume.entry(volume).or_default().push(item);
    }
    let mut all_gone = true;
    for (volume, items) in by_volume {
        let sources = items.iter().map(|item| journal_split(item.source)).collect();
        all_gone &= journal.retract_sources(volume, sources).is_some_and(|taken| {
            let mut taken = taken.iter().zip(items);
            taken.all(|(&taken, item)| taken > 0 || !item.staged_rows)
        });
    }
    all_gone
}

/// Finalize a non-archive op: the header's totals are its record's alone (`endings.rs`).
/// Archive ops finalize through [`finalize_archive_op`] with the driver's subkind.
pub(super) fn finalize_op_recorded(
    scope: &OpScope,
    kind: OpKind,
    execution_status: ExecutionStatus,
    endings: &Endings,
) {
    finalize_with(scope, kind, None, execution_status, endings);
}

/// Finalizes an op of `kind` with the header `endings` sums up; `archive` is an archive edit's
/// subkind, and whether it only added.
fn finalize_with(
    scope: &OpScope,
    kind: OpKind,
    archive: Option<(ArchiveSubkind, bool)>,
    execution_status: ExecutionStatus,
    endings: &Endings,
) {
    let HeaderCounts {
        item_count,
        items_done,
        items_skipped,
        items_brought_before,
        bytes_total,
    } = endings.header(execution_status);
    journal_finalize(
        scope,
        FinalizeInputs {
            execution_status,
            kind,
            archive_subkind: archive.map(|(subkind, _)| subkind),
            net_new: archive.is_some_and(|(_, net_new)| net_new),
            ended_at: now_secs(),
            item_count,
            items_done,
            items_skipped: Some(items_skipped),
            items_brought_before,
            landed: endings.took_effect() as u64,
            bytes_total,
            dev_summary: None,
        },
    );
}

/// [`finalize_op_recorded`] for a transfer that ended with `failed`, or with nothing wrong.
pub(super) fn finalize_transfer(state: &WriteOperationState, kind: OpKind, failed: Option<&WriteOperationError>) {
    state.endings.failed_with(failed);
    let execution_status = with_what_stayed(state, execution_status_from_error(failed));
    finalize_op_recorded(state.scope(), kind, execution_status, &state.endings);
}

/// Hands the history what a transfer couldn't bring over (`carry_on.rs`), and answers the status it ended
/// with: ❗ one that went through is only partly done where it left something behind. Every finalize of
/// a copy or move goes through it.
pub(super) fn with_what_stayed(state: &WriteOperationState, execution_status: ExecutionStatus) -> ExecutionStatus {
    let Some(left) = state.carry_on.not_transferred() else {
        return execution_status;
    };
    if let Some(journal) = state.scope().journal() {
        journal.record_not_transferred(left.for_the_log());
    }
    match execution_status {
        ExecutionStatus::Done => ExecutionStatus::PartlyDone,
        stopped => stopped,
    }
}

/// [`finalize_op_recorded`] for an op of one item that no engine state follows (a rename, a new
/// file or folder, a single trash): how its item ended, or `None` when it was refused.
pub(super) fn finalize_one_item(scope: &OpScope, kind: OpKind, ending: Option<ItemEnding>) {
    let endings = Endings::default();
    endings.plan(1, 0);
    let execution_status = match ending {
        Some(ending) => {
            endings.record(ending, 1);
            ExecutionStatus::Done
        }
        None => ExecutionStatus::Failed,
    };
    finalize_op_recorded(scope, kind, execution_status, &endings);
}

/// [`finalize_one_item`] for a rename or a create that failed. `waited` is its own state's record: a
/// call whose reply never came may have been made all the same (`transfer/cut_off_call.rs`).
pub(super) fn finalize_refused_item(scope: &OpScope, kind: OpKind, waited: &Endings) {
    waited.plan(1, 0);
    finalize_op_recorded(scope, kind, ExecutionStatus::Failed, waited);
}
