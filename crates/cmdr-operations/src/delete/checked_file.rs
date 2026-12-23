//! Deleting files on a volume one by one, for a caller that looked at each itself (a synchronize
//! run): the lock question first, then the delete, its outages waited out and its row journaled.

use std::sync::Arc;

use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::volume::{EntryKind, Volume};

use super::super::state::WriteOperationState;
use super::super::types::WriteOperationError;
use super::outage::{Listed, Removed, delete_entry};

/// The first of `paths` wearing a lock the OS would otherwise delete through
/// (`local_disk::locked_against_removal`), on a volume backed by the local filesystem: each asked at
/// the file the volume removes (`wire_paths::os_key_under`, anchored under the volume's root).
/// `None` straight away where no lock needs asking (macOS, Linux, a backend's paths).
pub(crate) async fn first_locked_path(
    volume: &Arc<dyn Volume>,
    state: &Arc<WriteOperationState>,
    paths: impl IntoIterator<Item = AppPathBuf>,
) -> Option<AppPathBuf> {
    if !crate::local_disk::ASKS_ABOUT_LOCKS {
        return None;
    }
    let root = volume.local_path()?;
    let paths: Vec<(AppPathBuf, std::path::PathBuf)> = paths
        .into_iter()
        .filter_map(|path| {
            let native = crate::wire_paths::os_key_under(&root, &path)?;
            Some((path, native))
        })
        .collect();
    // On the worker pool: a `stat`, which a dead share can hold for a long time.
    state
        .scope()
        .host()
        .runtime()
        .spawn_blocking(move || {
            paths
                .into_iter()
                .find_map(|(path, native)| crate::local_disk::locked_against_removal(&native).then_some(path))
        })
        .await
        .ok()
        .flatten()
}

/// Deletes the file or link at `at`, which the caller just read as `entry` and matched, waiting
/// out an outage, and journals it as deleted from `named`: a synchronize run deletes a replaced
/// entry where it set it aside, and the person knows it by its own name.
///
/// # Errors
///
/// What stopped it, named as `named`.
pub(crate) async fn delete_checked_file(
    volume: &Arc<dyn Volume>,
    volume_id: &str,
    state: &Arc<WriteOperationState>,
    at: &AppPath,
    named: &AppPath,
    entry: &cmdr_fs::entry::FileEntry,
) -> Result<(), WriteOperationError> {
    let listed = Listed {
        kind: EntryKind::of(entry),
        size: entry.size,
    };
    match delete_entry(volume, state, at, listed, None).await {
        Ok(Removed::Deleted) => super::super::journal::record_volume_leaf(
            state.scope(),
            cmdr_operation_log::types::EntryType::File,
            volume_id,
            named,
            None,
            entry.size.and_then(|size| i64::try_from(size).ok()),
            None,
            false,
            cmdr_operation_log::types::ItemOutcome::Done,
        ),
        // Someone else took it: what the step wanted holds, and this run removed nothing.
        Ok(Removed::AlreadyGone) => {}
        Err(stop) => return Err(stop.into_error(named, volume.as_ref())),
    }
    Ok(())
}
