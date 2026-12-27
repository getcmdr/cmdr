//! What a move knows about its top-level sources before it starts: the hints a same-volume
//! rename reads without walking anything, and the order the sources go in.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use super::preflight::{SourceHint, sources_in_tree_order};
use super::transfer_error::{PathRole, PathedVolumeError, WriteFailure};
use crate::scan_cache::ScanPreviews;
use crate::state::WriteOperationState;
use crate::transfer::transfer_driver::SourceLeaves;
use crate::transfer::volume_outage::through_outages;
use crate::transfer_tree::TreeOrder;
use crate::types::{VolumeCopyConfig, WriteOperationError};
use cmdr_fs::app_path::{AppName, AppPathBuf, PathArithmetic};
use cmdr_fs::volume::Volume;

/// The order a MOVE starts `sources` in: tree order, except for renames that run as a move
/// (`target_names.rs`), which keep the order they were given. ❗ That order is their dependency
/// order (`rename/bulk/by_move.rs`): in a chain `a → b, b → c`, `b` has to be out of the way
/// before `a` takes its name, whatever the two sort like.
pub(super) fn move_sources_in_order(
    state: &WriteOperationState,
    sources: &[AppPathBuf],
    hints: &HashMap<AppPathBuf, SourceHint>,
) -> Vec<AppPathBuf> {
    if !state.target_names.is_empty() {
        return sources.to_vec();
    }
    sources_in_tree_order(sources, hints, &TreeOrder::active(state.scope().host()))
}

/// Top-level-only source hints for the same-volume move fast path.
///
/// Unlike [`VolumePreflight`](super::preflight::VolumePreflight), this carries no recursive byte total — a
/// same-volume move is a rename and transfers zero bytes, so there's nothing to
/// drive a Size bar. We collect ONLY the per-top-level-item `is_directory` /
/// size hints (for the conflict resolver and `known_directory_paths`), at the
/// cost of one listing per distinct parent — O(top-level items), never a
/// subtree walk.
///
/// ❗ `is_directory` here means "merges as a directory": a REAL one, ❌ never a
/// link to one. A rename moves a link as the link, so a link meeting a
/// same-named folder is a type clash, and a merge that took it for a folder
/// would list the link's TARGET and rename its children out of a folder the
/// user never selected (#140).
pub(super) struct TopLevelMoveHints {
    pub source_hints: HashMap<AppPathBuf, SourceHint>,
}

impl TopLevelMoveHints {
    /// Top-level paths that are directories — same role as
    /// [`VolumePreflight::known_directory_paths`](super::preflight::VolumePreflight::known_directory_paths) (keeps bulk-skip file-only).
    pub(super) fn known_directory_paths(&self) -> HashSet<AppPathBuf> {
        self.source_hints
            .iter()
            .filter(|&(_path, hint)| hint.is_directory)
            .map(|(path, _hint)| path.clone())
            .collect()
    }
}

/// Collects top-level `is_directory` / size hints for a same-volume move WITHOUT
/// walking any subtree — the move is a rename, so a deep walk (which
/// `scan_for_copy` / `scan_for_copy_batch` do to count bytes) would be pure
/// waste, and it's exactly the 30–40 s "Verifying before move…" the fast path
/// exists to kill.
///
/// Consumes a cached TransferDialog preview when present, but trusts it only
/// for FILES: a copy scan answers "does this stream as a folder", and a link to
/// a folder does, so a preview can't tell a link from a directory. Every source
/// the preview didn't settle as a file (a directory, or a path it has no row
/// for) is read from its parent listing, whose `FileEntry` carries both flags.
/// Sources are grouped by PARENT and each distinct parent is listed ONCE
/// (`list_directory` is one round-trip per parent: a single pipelined op on
/// SMB, one parent listing on MTP). Cost is O(distinct parents), never
/// O(subtree).
pub(super) async fn top_level_move_hints(
    state: &Arc<WriteOperationState>,
    previews: &ScanPreviews,
    volume: &Arc<dyn Volume>,
    source_paths: &[AppPathBuf],
    config: &VolumeCopyConfig,
) -> Result<TopLevelMoveHints, WriteOperationError> {
    let mut source_hints = HashMap::with_capacity(source_paths.len());
    let mut from_listing: Vec<&AppPathBuf> = source_paths.iter().collect();
    // The preview store keys its scans typed, as the dialog's start held them: each
    // answer is filed under the source it names, and one this move didn't ask for is
    // left out.
    if let Some(cached) = config
        .preview_id
        .as_deref()
        .and_then(|preview_id| previews.take_cached_transfer_scan_at(preview_id, source_paths, config.os_junk_files))
    {
        for (typed, scan) in cached.per_path {
            if !source_paths.contains(&typed) {
                continue;
            }
            if !scan.top_level_is_directory {
                source_hints.insert(
                    typed,
                    SourceHint {
                        is_directory: false,
                        size: Some(scan.total_bytes),
                        // A rename counts items and moves no bytes.
                        leaves: SourceLeaves::one(0),
                        modified_at: scan.top_level_modified_at,
                        created_at: scan.top_level_created_at,
                    },
                );
            }
        }
        from_listing.retain(|path| !source_hints.contains_key(*path));
    }

    // Group what's left by parent and list each parent once, indexing entries
    // by name for an O(1) per-source lookup. Split by the app path: on Windows
    // `Path` read a POSIX volume's `/share/a\b.txt` as `b.txt` in `/share/a`,
    // so the move listed a folder that may not be there (failing the move) or
    // took the hint of `/share/a/b.txt`, another entry.
    let mut by_parent: HashMap<AppPathBuf, Vec<(&AppPathBuf, String)>> = HashMap::new();
    for path in from_listing {
        // A source with no listed name of its own (a root, a trailing `..`) gets no hint: the
        // move asks `entry_kind` of it. ❗ Matched by the listing's own spelling, so a name that
        // isn't UTF-8 finds its row too: without a size, an undo couldn't prove the file.
        let (Some(parent), Some(name)) = (path.parent(), path.file_name().map(AppName::wire)) else {
            continue;
        };
        by_parent
            .entry(parent.to_owned())
            .or_default()
            .push((path, name.into_owned()));
    }

    for (parent, paths) in by_parent {
        // A listing is safe to run twice, so a dropped share is waited for like
        // every other transfer step (cmdr-reports#112), and a give-up reads as
        // the lost connection, the parent as context.
        let entries = through_outages(state, &[volume], || async {
            volume
                .list_directory(&parent, None)
                .await
                .map_err(|e| PathedVolumeError::new(PathRole::Source, &parent, e))
        })
        .await
        .map_err(|failure| WriteFailure::from(failure).error)?;
        let by_name: HashMap<std::borrow::Cow<'_, str>, &cmdr_fs::entry::FileEntry> =
            entries.iter().map(|e| (e.name.wire(), e)).collect();
        for (path, name) in paths {
            let name = name.as_str();
            // A folder the listing can't vouch for (a Samba share lists a link
            // as one) gets no hint, so the move asks `entry_kind` of it
            // (`crate::hidden_links`, #613).
            if let Some(entry) = by_name
                .get(name)
                .filter(|entry| !crate::hidden_links::listed_folder_may_be_a_link(volume.as_ref(), entry))
            {
                // A share the OS mounted lists a link as a folder too, and a merge through one that
                // leads back up its own path would move everything beside it (#2224). One that won't
                // say gets no hint either.
                let Ok(met) = crate::hidden_links::as_met_at_a_clash(volume.as_ref(), path, entry).await else {
                    continue;
                };
                let is_directory = super::rename_merge::merges_as_a_directory(&met);
                let size = if is_directory { None } else { entry.size };
                source_hints.insert(
                    path.clone(),
                    SourceHint {
                        is_directory,
                        size,
                        leaves: SourceLeaves::scanned(is_directory, 1, 0),
                        modified_at: entry.modified_at,
                        created_at: entry.created_at,
                    },
                );
            }
            // A source missing from its parent listing surfaces later as a
            // per-source rename error; leave it out of the hint map (the loop
            // falls back to a trait probe for it).
        }
    }
    Ok(TopLevelMoveHints { source_hints })
}
