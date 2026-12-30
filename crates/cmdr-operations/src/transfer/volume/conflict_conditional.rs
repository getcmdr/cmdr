//! What "overwrite smaller" and "overwrite older" come to for one clash between volumes: the
//! comparison that turns each into an Overwrite or a Skip. Who asks, and what the answer does, is
//! `conflict.rs`'s.

use std::sync::Arc;

use cmdr_fs::app_path::AppPath;
use cmdr_fs::entry::FileEntry;
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::volume::{Volume, VolumeError};

use super::super::super::brought_before::looks_like_its_copy;
use super::super::super::state::WriteOperationState;
use super::super::super::types::ConflictResolution;
use super::super::volume_outage::through_outages;
use super::transfer_error::{PathRole, PathedVolumeError};

/// Volume-side counterpart of `reduce_conditional_resolution`. Maps the
/// conditional variants to `Overwrite` / `Skip` by comparing source vs dest
/// sizes (cheap: hints from the caller or one `get_metadata` round-trip each)
/// or `modified_at` timestamps (`get_metadata` on both sides).
///
/// Strict comparison: equal sizes / equal mtimes / unknown values all reduce
/// to `Skip`. Volume backends may not always populate `modified_at` (SMB
/// servers vary, MTP usually does); in that case `OverwriteOlder` skips,
/// which is the safe default.
///
/// A stat that FAILS is ❌ never an unknown value (#1694): it rides out a
/// dropped share ([`through_outages`]), and an error the wait can't cure fails
/// the item on its side, so the person's conditional is reported as not done
/// rather than skipped with no word. Only `NotFound` is an answer (nothing to
/// compare, so it skips).
#[allow(
    clippy::too_many_arguments,
    reason = "both sides' volume, path, and size hint, plus the operation for the outage wait"
)]
pub(super) async fn reduce_volume_conditional_resolution(
    state: &Arc<WriteOperationState>,
    resolution: ConflictResolution,
    source_volume: &Arc<dyn Volume>,
    source_app: &AppPath,
    dest_volume: &Arc<dyn Volume>,
    dest_app: &AppPath,
    source_size_hint: Option<u64>,
    dest_size_hint: Option<u64>,
) -> Result<ConflictResolution, PathedVolumeError> {
    let source = Side {
        volume: source_volume,
        path: source_app,
        role: PathRole::Source,
    };
    let dest = Side {
        volume: dest_volume,
        path: dest_app,
        role: PathRole::Destination,
    };
    Ok(match resolution {
        ConflictResolution::OverwriteSmaller => {
            let src_size = match source_size_hint {
                Some(s) => Some(s),
                None => source.stat(state).await?.and_then(|m| m.size),
            };
            let dst_size = match dest_size_hint {
                Some(s) => Some(s),
                None => dest.stat(state).await?.and_then(|m| m.size),
            };
            match (src_size, dst_size) {
                (Some(src), Some(dst)) if dst < src => ConflictResolution::Overwrite,
                (Some(src), Some(dst)) => {
                    log::info!(
                        target: "conflict_resolution",
                        // allowed-log-private: `src` and `dst` are byte sizes
                        "OverwriteSmaller (volume): skipping {} — destination not strictly smaller (src={src}, dst={dst})",
                        LogPrivate::path(dest_app)
                    );
                    ConflictResolution::Skip
                }
                _ => {
                    log::info!(
                        target: "conflict_resolution",
                        "OverwriteSmaller (volume): skipping {} — size unknown for source or destination (the volume backend may not surface it)",
                        LogPrivate::path(dest_app)
                    );
                    ConflictResolution::Skip
                }
            }
        }
        ConflictResolution::OverwriteOlder => {
            let src_t = source.stat(state).await?.and_then(|m| m.modified_at);
            let dst_t = dest.stat(state).await?.and_then(|m| m.modified_at);
            match (src_t, dst_t) {
                (Some(src), Some(dst)) if dst < src => ConflictResolution::Overwrite,
                (Some(_), Some(_)) => {
                    log::info!(
                        target: "conflict_resolution",
                        "OverwriteOlder (volume): skipping {} — destination not strictly older than source",
                        LogPrivate::path(dest_app)
                    );
                    ConflictResolution::Skip
                }
                _ => {
                    log::info!(
                        target: "conflict_resolution",
                        "OverwriteOlder (volume): skipping {} — modified time unknown for source or destination (some SMB servers don't surface it)",
                        LogPrivate::path(dest_app)
                    );
                    ConflictResolution::Skip
                }
            }
        }
        other => other,
    })
}

/// Whether the stopped job this one takes the rest of brought `source`, headed for the taken `dest`, over
/// already, and neither side changed since (`../../brought_before.rs`). A move finishes it at its end
/// (`both_places.rs`).
pub(super) async fn was_brought_before(
    state: &Arc<WriteOperationState>,
    source: (&Arc<dyn Volume>, &AppPath),
    dest: (&Arc<dyn Volume>, &AppPath),
) -> Result<bool, PathedVolumeError> {
    let before = state.placed.before.get();
    let Some(landed) = before.and_then(|before| before.app_place_of(source.1, dest.1)) else {
        return Ok(false);
    };
    let side = |volume, path, role| Side { volume, path, role };
    let from = side(source.0, source.1, PathRole::Source).stat(state).await?;
    let to = side(dest.0, landed, PathRole::Destination).stat(state).await?;
    let (Some(from), Some(to)) = (from, to) else {
        return Ok(false);
    };
    if !looks_like_its_copy(&from, &to) {
        return Ok(false);
    }
    state.both_places.note(source.1, landed, from.size.unwrap_or_default());
    Ok(true)
}

/// One side of a conditional's comparison, stat'd for the facts it compares.
struct Side<'a> {
    volume: &'a Arc<dyn Volume>,
    path: &'a AppPath,
    role: PathRole,
}

impl Side<'_> {
    /// `get_metadata`, riding out a dropped share (a stat is safe to run
    /// twice). A side that isn't there is an answer, with no facts to compare
    /// (`None`, which skips); what the wait can't cure fails the item on this side.
    async fn stat(&self, state: &Arc<WriteOperationState>) -> Result<Option<FileEntry>, PathedVolumeError> {
        let asked = through_outages(state, &[self.volume], || async {
            self.volume
                .get_metadata(self.path)
                .await
                .map_err(|e| PathedVolumeError::new(self.role, self.path, e))
        })
        .await;
        match asked {
            Ok(entry) => Ok(Some(entry)),
            Err(e) if matches!(e.error, VolumeError::NotFound(_)) => Ok(None),
            Err(e) => Err(e),
        }
    }
}
