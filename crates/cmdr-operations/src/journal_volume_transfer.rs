//! The rows one top-level source of a volume copy or a cross-volume move leaves: a leaf per landed
//! file, each naming both ends.

use cmdr_fs::app_path::{AppPath, AppPathBuf, Namer};
use cmdr_fs::volume::{LandedModified, NodeIdentity};
use cmdr_operation_log::types::{EntryType, ItemOutcome, RowRole};

use super::super::journal_landed::LandedReadBack;
use super::super::ledger::WrittenFile;
use super::super::scope::OpScope;
use super::split::{journal_split_app, rebased_by_text};
use super::{LandedFrom, TransferRoots, record_split_row};

/// Record the per-file `rollback_unit` rows a volume copy / cross-volume move
/// landed for ONE top-level source. A FILE source records one leaf (`created_files`
/// empty, `dest_root` = the landed dest path, `file_size` known). A DIRECTORY
/// source records one leaf per `created_files` entry (a dest path under
/// `dest_root`), its source the original it came from (`originals`: its own name, though
/// it may have landed as `a (1).txt` beside a taken one, and an undo needs the real one),
/// carrying the size the leaf was written with. Each leaf's mtime is
/// the landed file's own: what its write reported (`WrittenFile::landed_modified`),
/// else what `landed` read back ([`LandedReadBack`]), else `None`. Its original's own is
/// what the copy read (`WrittenFile::source_modified`, or `file_modified` for a FILE
/// source), which the undo checks before it deletes the copy. `overwrote` applies to the
/// whole source's leaves — op-wide rollback
/// eligibility is the OR of these, so marking a source that overwrote anything is
/// honest (deleting the copies can't restore an overwritten original). The created
/// directories are journaled separately, after all files, via
/// `record_created_dirs_on`.
#[allow(clippy::too_many_arguments, reason = "the natural fields of a volume transfer")]
pub(crate) fn record_volume_transfer_source(
    scope: &OpScope,
    source_volume_id: &str,
    source_namer: Namer,
    source_app: &AppPath,
    dest_volume_id: &str,
    dest_app: &AppPath,
    source_is_dir: bool,
    created_files: &[WrittenFile<AppPathBuf>],
    file_size: Option<i64>,
    file_modified: Option<u64>,
    landed: &LandedReadBack,
    overwrote: bool,
    originals: &LandedFrom,
) {
    // The roots as the drivers hold them, the walk under them placed typed.
    let roots = TransferRoots {
        source: source_app,
        source_namer,
        dest: dest_app,
    };
    if source_is_dir {
        for leaf in created_files {
            let ends = originals
                .original_of(roots, &leaf.path)
                .map(|original| journal_split_app(&original));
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
                leaf.source_modified.and_then(|secs| i64::try_from(secs).ok()),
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
            file_modified.and_then(|secs| i64::try_from(secs).ok()),
            overwrote,
            ItemOutcome::Done,
            landed.node(dest_app),
        );
    }
}

/// Record the row of an EMPTY folder a cross-volume move carried from `original` to `landed`:
/// no file brings it home, so its own row says where that is. No size and no date, which a folder
/// proves nothing by; the undo checks that it's `node`, where one is known, and empty.
pub(crate) fn record_moved_empty_folder(
    scope: &OpScope,
    (source_volume_id, original): (&str, &AppPath),
    (dest_volume_id, landed): (&str, &AppPath),
    node: Option<NodeIdentity>,
) {
    record_split_row(
        scope,
        EntryType::Dir,
        RowRole::RollbackUnit,
        source_volume_id,
        journal_split_app(original),
        Some((dest_volume_id, journal_split_app(landed))),
        None,
        None,
        None,
        false,
        ItemOutcome::Done,
        node,
    );
}
