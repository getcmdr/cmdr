//! A copied file whose destination lists its name, or a folder's above it, for an item no path
//! reaches (`crate::out_of_reach`): it stays out, and the completion says why. ❌ Never written,
//! which would stand a second, identical-looking one beside it.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use super::dest_chain::incoming_folder_for;
use super::settle::{PerFileCtx, record_file_done};
use crate::endings::NotLanded;
use crate::error_classification::IoResultExt;
use crate::scan_source_tracker::FileVerdict;
use crate::state::WriteOperationState;
use crate::types::WriteOperationError;

/// The topmost level from `root` down to `dest` (inclusive) whose folder lists its name for an item
/// no path reaches. Nothing to ask of an ASCII path, or in a folder this operation made.
fn level_out_of_reach(
    state: &WriteOperationState,
    root: &Path,
    dest: &Path,
    known_dirs: &HashSet<PathBuf>,
) -> Result<Option<PathBuf>, WriteOperationError> {
    let Ok(below) = dest.strip_prefix(root) else {
        return Ok(None);
    };
    if below.as_os_str().is_ascii() {
        return Ok(None);
    }
    let mut folder = root.to_path_buf();
    for segment in below {
        // allowed-std-join: the local copy engine's native paths
        let level = folder.join(segment);
        if !segment.is_ascii() && !known_dirs.contains(&level) {
            if state.placed.holds(&folder) {
                return Ok(None);
            }
            if state.out_of_reach.holds_name(&folder, segment).with_path(&folder)? {
                return Ok(Some(level));
            }
        }
        folder = level;
    }
    Ok(None)
}

/// Whether `source`, which would land at `dest`, stays out: its name or a folder's above it is
/// taken by an item no path reaches. Tells the operation about the item that stays (the folder, for
/// one of its files), and answers the level it would have landed at.
pub(super) fn left_out_at(
    state: &WriteOperationState,
    source: &Path,
    root: &Path,
    dest: &Path,
    known_dirs: &HashSet<PathBuf>,
) -> Result<Option<PathBuf>, WriteOperationError> {
    let Some(level) = level_out_of_reach(state, root, dest, known_dirs)? else {
        return Ok(None);
    };
    let left_out = incoming_folder_for(source, dest, &level);
    let into = level.parent().unwrap_or(root);
    state.note_name_taken_out_of_reach(
        crate::wire_paths::engine_text(&left_out),
        &crate::wire_paths::engine_text(into),
    );
    Ok(Some(level))
}

/// [`left_out_at`] for one file of the copy loop: counted as skipped, and with it every later file
/// of a folder that stays out (`skipped_subtrees`).
#[allow(
    clippy::too_many_arguments,
    reason = "The item, where it lands, and the per-file accounting a skip updates."
)]
pub(super) fn skip_if_left_out(
    source: &Path,
    dest: &Path,
    root: &Path,
    known_dirs: &HashSet<PathBuf>,
    write_weight: u64,
    ctx: &PerFileCtx<'_>,
    files_done: &mut usize,
    bytes_done: &mut u64,
    skipped_subtrees: &mut HashMap<PathBuf, NotLanded>,
) -> Result<Option<FileVerdict>, WriteOperationError> {
    let Some(level) = left_out_at(ctx.state, source, root, dest, known_dirs)? else {
        return Ok(None);
    };
    if level != dest {
        skipped_subtrees.insert(level, NotLanded::OutOfReach);
    }
    let verdict = FileVerdict::Skipped(NotLanded::OutOfReach);
    record_file_done(ctx, source, write_weight, files_done, bytes_done, verdict);
    Ok(Some(verdict))
}
