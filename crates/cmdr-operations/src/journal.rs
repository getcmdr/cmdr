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

use cmdr_fs::app_path::{AppPath, AppPathBuf, PathArithmetic};
use cmdr_fs::volume::{DEFAULT_VOLUME_ID, LandedModified, NodeIdentity};
use cmdr_operation_log::capture::FinalizeInputs;
use cmdr_operation_log::types::RowRole;
use cmdr_operation_log::types::{
    ArchiveSubkind, EntryType, ExecutionStatus, Initiator, ItemOutcome, NotRollbackableReason, OpKind, OperationId,
};
use cmdr_operation_log::writer::{JournalItem, OpenOperation};

use super::journal_landed::LandedReadBack;
use super::ledger::WrittenFile;
use super::scope::OpScope;
use super::types::{WriteOperationError, WriteOperationType};
use cmdr_operation_log::types::{SearchCoverage, SearchCoverageReason};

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

/// What a compress packed, for its undo, and what the delete of it took.
#[path = "journal_originals.rs"]
mod originals;
pub(super) use originals::{OriginalsGone, finalize_op_counting, record_packed_originals};

/// Open a local-FS managed op in the journal (header only; the schema opens it
/// `not_rollbackable` until finalize computes eligibility). `item_count` is the
/// provisional planned total (the top-level source count, known before the scan);
/// `finalize_op` refines it to the scanned total. `dest_volume_id` is `Some("root")`
/// for a local copy/move (the destination is on the local FS) and `None` for a
/// delete/trash (no destination volume).
pub(super) fn open_local_op(
    scope: &OpScope,
    op_id: &OperationId,
    kind: OpKind,
    initiator: Initiator,
    item_count: u64,
    dest_volume_id: Option<&str>,
) {
    scope.open_journal(OpenOperation {
        op_id: op_id.clone(),
        kind,
        initiator,
        source_volume_id: Some(scope.local_header_ids().0.to_string()),
        // A both-local transfer between two volumes names its destination's.
        dest_volume_id: dest_volume_id.map(|id| match id {
            DEFAULT_VOLUME_ID => scope.local_header_ids().1.to_string(),
            other => other.to_string(),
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
    source_volume_id: &str,
    dest_volume_id: Option<&str>,
    item_count: u64,
) {
    scope.open_journal(OpenOperation {
        op_id: op_id.clone(),
        kind,
        initiator,
        source_volume_id: Some(source_volume_id.to_string()),
        dest_volume_id: dest_volume_id.map(str::to_string),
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
/// where there's no dest or the caller can't vouch for one. `seq` is assigned by
/// the journal in recording order.
#[allow(clippy::too_many_arguments, reason = "the natural fields of a journal row")]
pub(super) fn record_local_leaf(
    scope: &OpScope,
    entry_type: EntryType,
    source: &Path,
    dest: Option<&Path>,
    size: Option<i64>,
    mtime: Option<i64>,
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
        overwrote,
        outcome,
        landed,
    );
}

/// Record the `rollback_unit` row of one top-level item the OS moved to the Trash, with its in-Trash location
/// `in_trash` as the dest. Without one there's no way back, so the op is noted not rollbackable (#1737).
///
/// Also records WHICH node landed there, read with one `lstat` right after the trash, so an undo moves back only
/// that node: the Trash hands a freed name to the next item trashed under it (`cmdr-operation-log` DETAILS § "A
/// trashed item must still be the one trashed"). A stat that fails here records no identity, and the undo keeps the
/// checks a row from before identities gets.
pub(super) fn record_trashed(
    scope: &OpScope,
    entry_type: EntryType,
    source: &Path,
    in_trash: Option<&Path>,
    size: Option<i64>,
    mtime: Option<i64>,
) {
    if in_trash.is_none() {
        note_not_rollbackable(scope, NotRollbackableReason::TrashLocationUnknown);
    }
    let dest_identity = in_trash
        .and_then(|path| Some((path, std::fs::symlink_metadata(path).ok()?)))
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
    source_volume_id: &str,
    source: &AppPath,
    dest: Option<(&str, &AppPath)>,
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
        overwrote,
        outcome,
        None,
    );
}

/// What an in-place write changed on one item, for its journal row: its attributes (Change
/// attributes) or its tags value (a tag rename).
pub(super) enum InPlaceChange {
    Attributes(cmdr_fs::metadata::AttributesChange),
    #[cfg(not(target_family = "wasm"))]
    Tags(cmdr_fs::entry::TagsChange),
}

/// Record one in-place row: the item at `path` on `volume_id` (its REAL id), what it held
/// before the write, and what the write LEFT. Called right after each write, so `seq` is write
/// order, which the undo's `seq DESC` stream relies on to restore folders in an access-safe
/// order (`attributes/DETAILS.md` § "Access order"), and leaves alone an item someone changed
/// since (it no longer reads the after).
pub(super) fn record_in_place_change(
    scope: &OpScope,
    entry_type: EntryType,
    volume_id: &str,
    path: &AppPath,
    change: InPlaceChange,
) {
    let (source_dir, source_name) = journal_split_app(path);
    let (attributes, tags) = match change {
        InPlaceChange::Attributes(change) => (Some(change), None),
        #[cfg(not(target_family = "wasm"))]
        InPlaceChange::Tags(change) => (None, Some(change)),
    };
    journal_record_items(
        scope,
        vec![JournalItem {
            seq: 0,
            entry_type,
            row_role: RowRole::RollbackUnit,
            source_volume_id: volume_id.to_string(),
            source_dir,
            source_name,
            dest_volume_id: None,
            dest_dir: None,
            dest_name: None,
            size: None,
            mtime: None,
            outcome: ItemOutcome::Done,
            overwrote: false,
            dest_identity: None,
            tags,
            attributes,
        }],
    );
}

/// Record the per-file `rollback_unit` rows a volume copy / cross-volume move
/// landed for ONE top-level source. A FILE source records one leaf (`created_files`
/// empty, `dest_root` = the landed dest path, `file_size` known). A DIRECTORY
/// source records one leaf per `created_files` entry (a dest path under
/// `dest_root`), its source rebased onto `source_root` from the tail under
/// `dest_root`, carrying the size the leaf was written with. Each leaf's mtime is
/// the landed file's own: what its write reported (`WrittenFile::landed_modified`),
/// else what `landed` read back ([`LandedReadBack`]), else `None`. `overwrote` applies to the whole source's leaves — op-wide rollback
/// eligibility is the OR of these, so marking a source that overwrote anything is
/// honest (deleting the copies can't restore an overwritten original). The created
/// directories are journaled separately, after all files, via
/// [`record_created_dirs_on`].
#[allow(clippy::too_many_arguments, reason = "the natural fields of a volume transfer")]
pub(super) fn record_volume_transfer_source(
    scope: &OpScope,
    source_volume_id: &str,
    source_app: &AppPath,
    dest_volume_id: &str,
    dest_app: &AppPath,
    source_is_dir: bool,
    created_files: &[WrittenFile<AppPathBuf>],
    file_size: Option<i64>,
    landed: &LandedReadBack,
    overwrote: bool,
) {
    record_volume_move_source(
        scope,
        source_volume_id,
        source_app,
        dest_volume_id,
        dest_app,
        source_is_dir,
        created_files,
        file_size,
        landed,
        overwrote,
        &HashMap::new(),
    );
}

/// [`record_volume_transfer_source`] for a move, which knows the original each
/// landed file came from (`originals`, by where it landed): a file that landed as
/// `a (1).txt` beside a taken name is journaled as `a.txt`, so an undo brings it
/// home under its own name. A file missing there is rebased like a copy's.
#[allow(clippy::too_many_arguments, reason = "the natural fields of a volume transfer")]
pub(super) fn record_volume_move_source(
    scope: &OpScope,
    source_volume_id: &str,
    source_app: &AppPath,
    dest_volume_id: &str,
    dest_app: &AppPath,
    source_is_dir: bool,
    created_files: &[WrittenFile<AppPathBuf>],
    file_size: Option<i64>,
    landed: &LandedReadBack,
    overwrote: bool,
    originals: &HashMap<AppPathBuf, AppPathBuf>,
) {
    // The roots as the drivers hold them, the walk under them joined typed, so
    // each leaf's tail under `dest_root` rebases onto `source_root` by whole app
    // names: a POSIX server's `a\b` stays one name on Windows, where `std::path`
    // split it.
    // Only between canonical roots: a volume-relative root (a share suite's
    // `cmdr-test-…/tree`) or another row-spelled value has no typed place, so its
    // leaves rebase by `std::path` as they always did.
    let typed_roots = source_app.is_canonical() && dest_app.is_canonical();
    if source_is_dir {
        for leaf in created_files {
            let rel = typed_roots.then(|| leaf.path.strip_prefix(dest_app)).flatten();
            let ends = match rel {
                Some(_) if let Some(original) = originals.get(&leaf.path) => Some(journal_split_app(original)),
                // A selected link is its own one leaf, with nothing to join.
                Some(rel) if rel.is_empty() => Some(journal_split_app(source_app)),
                Some(rel) => source_app
                    .join_relative(&rel)
                    .ok()
                    .map(|source| journal_split_app(&source)),
                None => None,
            };
            let (source_ends, dest_ends) = match ends {
                Some(source_ends) => (source_ends, journal_split_app(&leaf.path)),
                None => {
                    // A leaf outside the root is its own source, as `Path::join`
                    // of an absolute tail answered. Only a test's row-spelled root
                    // reaches here (every start anchors its roots typed), so the tail
                    // rebases by text (`rebased_by_text`); the destination end is the
                    // leaf the walk joined, split as one (a `\` in it is a name
                    // character even on Windows).
                    (
                        rebased_by_text(source_app, dest_app, &leaf.path),
                        journal_split_app(&leaf.path),
                    )
                }
            };
            record_split_row(
                scope,
                EntryType::File,
                RowRole::RollbackUnit,
                source_volume_id,
                source_ends,
                Some((dest_volume_id, dest_ends)),
                leaf.identity.recorded_size().and_then(|size| i64::try_from(size).ok()),
                match leaf.landed_modified {
                    LandedModified::Known(secs) => secs.and_then(|secs| i64::try_from(secs).ok()),
                    LandedModified::Unknown => landed.modified(&leaf.path),
                },
                overwrote,
                ItemOutcome::Done,
                landed.node(&leaf.path),
            );
        }
    } else {
        // A file source's two ends, split by the app path (a top-level `a\b.txt` is
        // one name on Windows too, #1457); every other row keeps its bytes.
        record_split_row(
            scope,
            EntryType::File,
            RowRole::RollbackUnit,
            source_volume_id,
            journal_split_app(source_app),
            Some((dest_volume_id, journal_split_app(dest_app))),
            file_size,
            landed.modified(dest_app),
            overwrote,
            ItemOutcome::Done,
            landed.node(dest_app),
        );
    }
}

/// Record one `search_only` row (a leaf beneath a trashed / same-FS-moved
/// top-level unit — searchable but never a reversal unit).
/// Volume-aware: `source_volume_id` and the optional `dest` volume carry the real
/// ids (the local callers pass `"root"`).
#[allow(clippy::too_many_arguments, reason = "the natural fields of a journal row")]
pub(super) fn record_search_leaf(
    scope: &OpScope,
    entry_type: EntryType,
    source_volume_id: &str,
    source: &Path,
    dest: Option<(&str, &Path)>,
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
    source_volume_id: &str,
    source: &AppPath,
    dest: Option<(&str, &AppPath)>,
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
    source_volume_id: &str,
    source: &Path,
    dest: Option<(&str, &Path)>,
    size: Option<i64>,
    mtime: Option<i64>,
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
        overwrote,
        outcome,
        dest_identity,
    );
}

/// The source end of `leaf`, a leaf the walk joined under `dest_root`, rebased onto
/// `source_root` by text, for roots with no typed place (a row spelling): the tail after the
/// destination root's text, joined under the source root's with a `/`, as POSIX's `Path::join`
/// joined it. A leaf outside the root is its own source.
fn rebased_by_text(source_root: &AppPath, dest_root: &AppPath, leaf: &AppPath) -> (String, String) {
    let (source_text, dest_text, leaf_text) = (source_root.wire(), dest_root.wire(), leaf.wire());
    let source = match leaf_text.strip_prefix(dest_text.trim_end_matches('/')) {
        Some("") => source_text.into_owned(),
        Some(tail) if tail.starts_with('/') => format!("{}{tail}", source_text.trim_end_matches('/')),
        _ => return journal_split_app(leaf),
    };
    match AppPath::from_listed_row(&source) {
        Ok(source) => journal_split_app(&source),
        Err(_) => journal_split_app(leaf),
    }
}

/// [`record_row`] with each end already split into its (folder text, name).
#[allow(clippy::too_many_arguments, reason = "the natural fields of a journal row")]
fn record_split_row(
    scope: &OpScope,
    entry_type: EntryType,
    row_role: RowRole,
    source_volume_id: &str,
    (source_dir, source_name): (String, String),
    dest: Option<(&str, (String, String))>,
    size: Option<i64>,
    mtime: Option<i64>,
    overwrote: bool,
    outcome: ItemOutcome,
    dest_identity: Option<NodeIdentity>,
) {
    let (dest_volume_id, dest_dir, dest_name) = match dest {
        Some((vol, (dd, dn))) => (Some(vol.to_string()), Some(dd), Some(dn)),
        None => (None, None, None),
    };
    journal_record_items(
        scope,
        vec![JournalItem {
            seq: 0,
            entry_type,
            row_role,
            source_volume_id: source_volume_id.to_string(),
            source_dir,
            source_name,
            dest_volume_id,
            dest_dir,
            dest_name,
            size,
            mtime,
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
pub(super) fn record_created_dirs_on(scope: &OpScope, dest_volume_id: &str, dirs: &[AppPathBuf]) {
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
            false,
            ItemOutcome::Done,
            None,
        );
    }
}

/// Journal the terminal state of a `run_instant` create (mkdir / mkfile) on
/// volume `volume_id` (`"root"` for the local drive). On success the created path
/// is a net-new item (source == dest, so the rollback removes it if still
/// empty/unchanged); on failure the op finalizes `failed` with no item. The
/// matching open call must have opened on the same `scope`.
pub(super) fn journal_instant_create(
    scope: &OpScope,
    kind: OpKind,
    entry_type: EntryType,
    volume_id: &str,
    created: Option<&AppPath>,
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
            finalize_op(scope, kind, ExecutionStatus::Done);
        }
        None => finalize_op(scope, kind, ExecutionStatus::Failed),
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

/// Take back the rows this op recorded for `source` and everything under it, for a staged move
/// whose landing found `final_dest` taken and left `source` alone: those rows name destinations
/// the move never reached. `staged_rows` says phase 2 staged something for it, so rows MUST have
/// been recorded: a retraction that took none then matched nothing, and the rows are still
/// there. `true` only when the rows are surely gone (also with no journal installed); `false`
/// when the log couldn't say or took none it should have, and the caller then voids the op as it
/// always did.
pub(super) fn retract_source(scope: &OpScope, source: &Path, final_dest: &Path, staged_rows: bool) -> bool {
    let Some(journal) = scope.journal() else { return true };
    let (dir, name) = journal_split(source);
    let (volume, _) = scope.local_ids_for(source, Some(final_dest));
    match journal.retract_source(volume, &dir, &name) {
        Some(taken) => taken > 0 || !staged_rows,
        None => false,
    }
}

/// The op's terminal header aggregates — planned total, completed items, and
/// total bytes — read from the live status cache the queue UI drives. Returned as
/// `(item_count, items_done, bytes_total)`; `item_count` is `None` when no real
/// scanned total is available (an instant op, or a direct-call test that never
/// registered a status row), so finalize keeps the provisional open-time value.
///
/// `completed` is what the op's terminal event said it finished: the status cache
/// moves only on a throttled progress frame, so a delete or trash that finishes inside
/// the first frame still reads `0` done there (#1433). It raises `items_done`, capped
/// at the planned total.
fn header_totals_from_status(scope: &OpScope, completed: usize) -> (Option<u64>, u64, u64) {
    let status = scope
        .journal()
        .and_then(|journal| scope.status().snapshot(journal.op_id().as_str(), None));
    match status {
        Some(status) if status.files_total > 0 => (
            Some(status.files_total as u64),
            status.files_done.max(completed.min(status.files_total)) as u64,
            status.bytes_total,
        ),
        _ => (None, completed as u64, 0),
    }
}

/// Finalize a local-FS op with a non-archive terminal state. Archive ops
/// (compress) finalize through [`finalize_archive_op`] with the driver's subkind.
/// The header aggregates are refined from the status cache (the header-aggregate rider) so the alpha
/// dialog renders a real "Copy N items" instead of zero.
pub(super) fn finalize_op(scope: &OpScope, kind: OpKind, execution_status: ExecutionStatus) {
    finalize_op_reporting(scope, kind, execution_status, 0);
}

/// [`finalize_op`] for an op whose terminal event reported `completed` items done
/// (`header_totals_from_status` says why the status cache alone can miss them).
pub(super) fn finalize_op_reporting(
    scope: &OpScope,
    kind: OpKind,
    execution_status: ExecutionStatus,
    completed: usize,
) {
    let (item_count, items_done, bytes_total) = header_totals_from_status(scope, completed);
    journal_finalize(
        scope,
        FinalizeInputs {
            execution_status,
            kind,
            archive_subkind: None,
            net_new: false,
            ended_at: now_secs(),
            item_count,
            items_done,
            bytes_total,
            dev_summary: None,
        },
    );
}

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
pub(super) fn finalize_archive_op(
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

/// Open an archive-edit managed op in the journal. Unlike [`open_local_op`] this
/// records the parent (archive) volume, which may be remote (SMB / MTP). The
/// op opens `not_rollbackable` until [`finalize_archive_op`] computes eligibility
/// from the subkind + net-new flag.
pub(super) fn open_archive_op(scope: &OpScope, op_id: &OperationId, initiator: Initiator, parent_volume_id: &str) {
    open_archive_op_between(scope, op_id, initiator, parent_volume_id, parent_volume_id, 0);
}

/// Open a fresh compress in the journal: the sources live on `source_volume_id`
/// and the archive lands on `parent_volume_id`, which are different volumes for a
/// Mac-to-phone compress. `item_count` is the provisional top-level source count;
/// [`finalize_archive_op`] refines it to what was packed.
pub(super) fn open_compress_op(
    scope: &OpScope,
    op_id: &OperationId,
    initiator: Initiator,
    source_volume_id: &str,
    parent_volume_id: &str,
    item_count: u64,
) {
    open_archive_op_between(scope, op_id, initiator, source_volume_id, parent_volume_id, item_count);
}

pub(super) fn open_archive_op_between(
    scope: &OpScope,
    op_id: &OperationId,
    initiator: Initiator,
    source_volume_id: &str,
    dest_volume_id: &str,
    item_count: u64,
) {
    scope.open_journal(OpenOperation {
        op_id: op_id.clone(),
        kind: OpKind::ArchiveEdit,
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
pub(super) fn record_compress_archive(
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
            outcome: ItemOutcome::Done,
            overwrote: !net_new,
            dest_identity: None,
            tags: None,
            attributes: None,
        }],
    );
}
