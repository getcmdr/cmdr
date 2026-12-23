//! The rows one top-level source of a volume copy or a cross-volume move leaves: a leaf per landed
//! file, each naming both ends.

use std::collections::HashMap;

use cmdr_fs::app_path::{AppPath, AppPathBuf, PathArithmetic};
use cmdr_fs::volume::LandedModified;
use cmdr_operation_log::types::{EntryType, ItemOutcome, RowRole};

use super::super::journal_landed::LandedReadBack;
use super::super::ledger::WrittenFile;
use super::super::scope::OpScope;
use super::{journal_split_app, record_split_row};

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
pub(crate) fn record_volume_transfer_source(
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
pub(crate) fn record_volume_move_source(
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
