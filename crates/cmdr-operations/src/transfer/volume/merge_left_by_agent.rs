//! What an agent's walk leaves where it is, and how it's counted: protected entries (credentials, a
//! profile, Cmdr's data, a landing the person didn't agree to) and links it can't land.
//! `merge.rs` asks here for each child before it asks the destination anything.

use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::entry::FileEntry;
use cmdr_fs::log_error::LogError;
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::volume::{ScanBoundary, ScanStop, ScanStopSignal, Volume};
use cmdr_operation_log::types::SkipReason;

use super::super::super::endings::NotLanded;
use super::super::super::protected_check::{self, End, Entry};
use super::super::super::state::WriteOperationState;
use super::super::super::transfer_tree::NodeId;
use super::super::super::types::SkipCause;
use super::super::transfer_driver::SourceProgress;
use super::super::volume_outage::through_outages;
use super::merge_ctx::CreatedPaths;
use super::merge_leaves::LeafPool;
use super::rename_merge::merges_as_a_directory;
use super::transfer_error::{PathRole, PathedVolumeError, failed_path_text};

/// A child the walk is about to carry, as the check for protected ground sees it.
pub(super) struct AgentsChild<'a> {
    pub(super) entry: &'a FileEntry,
    pub(super) source: &'a AppPath,
    /// `None` for a name the destination can't hold.
    pub(super) landing: Option<AppPathBuf>,
    /// This operation made the folder it lands in, so it merges into nothing.
    pub(super) into_a_new_folder: bool,
}

impl AgentsChild<'_> {
    /// Whether it's a protected entry where it sits (credentials, a profile, Cmdr's data), or one
    /// whose LANDING is protected or autostart ground the person didn't agree to there
    /// (`app/.git/hooks/x` merging into a repo, `Library/LaunchAgents` into a home), or Cmdr's data,
    /// each by name (`host::ProtectedEntries`). Never for a person's transfer.
    ///
    /// ❗ A share that's gone can't be looked at: the walk waits for it, ❌ never lets the entry
    /// through, and ❌ never calls it protected (`crate::protected_check`).
    pub(super) async fn must_stay(
        &self,
        pool: &mut LeafPool<'_>,
        state: &Arc<WriteOperationState>,
        source_volume: &Arc<dyn Volume>,
        dest_volume: &Arc<dyn Volume>,
    ) -> Result<bool, PathedVolumeError> {
        if state.protected.is_none() {
            return Ok(false);
        }
        let judged = Entry {
            source: self.source,
            is_folder: merges_as_a_directory(self.entry),
            landing: self.landing.as_deref(),
            into_a_new_folder: self.into_a_new_folder,
        };
        let failed_at = |end, at: &AppPath, error| {
            let role = match end {
                End::Source => PathRole::Source,
                End::Destination => PathRole::Destination,
            };
            PathedVolumeError::new(role, at, error)
        };
        let asked = protected_check::stays_out(state, source_volume, dest_volume, &judged, failed_at);
        pool.drive(asked).await
    }

    /// Leaves it out as protected, `node` its row: a folder with everything in it.
    pub(super) async fn leave(
        &self,
        pool: &mut LeafPool<'_>,
        state: &Arc<WriteOperationState>,
        created: &CreatedPaths,
        progress: &Arc<SourceProgress>,
        source_volume: &Arc<dyn Volume>,
        node: Option<NodeId>,
    ) {
        match merges_as_a_directory(self.entry) {
            true => leave_folder_out(pool, state, created, progress, source_volume, self.source, node).await,
            false => {
                let cause = LeftByAgent::Protected;
                leave_out(state, created, progress, self.entry, self.source, node, cause);
            }
        }
    }
}

/// What an agent's walk leaves out ([`leave_out`]).
#[derive(Clone, Copy)]
pub(super) enum LeftByAgent {
    Protected,
    Link,
}

/// Leaves one child of an agent's walk where it is: named in the skip list with `cause`, kept by a
/// move's sweep (`CreatedPaths::record_skip`, so its folder stays and nothing reads as "appeared"),
/// and credited to the bars like any skip. A protected folder is [`leave_folder_out`]'s.
pub(super) fn leave_out(
    state: &WriteOperationState,
    created: &CreatedPaths,
    progress: &Arc<SourceProgress>,
    entry: &FileEntry,
    child: &AppPath,
    node: Option<NodeId>,
    cause: LeftByAgent,
) {
    let why = NotLanded::because(match cause {
        LeftByAgent::Protected => SkipReason::Protected,
        LeftByAgent::Link => SkipReason::LinkNotFollowed,
    });
    let cause = match cause {
        LeftByAgent::Protected => SkipCause::Protected,
        LeftByAgent::Link => SkipCause::Link,
    };
    state.skips.record(failed_path_text(child), cause);
    let skipped_bytes = if entry.is_directory { 0 } else { entry.size.unwrap_or(0) };
    created.record_skip(child.to_owned(), why);
    progress.skip_leaf(skipped_bytes, node, why);
}

/// How long the count of a folder left out may take: it's for the numbers alone, so ❌ never what
/// holds up the rest of the transfer.
const COUNT_FOR: Duration = Duration::from_secs(20);

/// [`leave_out`] for a protected folder, which stays with everything in it: every file under it
/// counts as left out (one scan, paid only here), so the counts add up to what was planned. One
/// entry for a whole folder once hid most of what a move had left behind (#2594).
///
/// The count stops at a Cancel, mid-listing too, and after [`COUNT_FOR`].
async fn leave_folder_out(
    pool: &mut LeafPool<'_>,
    state: &Arc<WriteOperationState>,
    created: &CreatedPaths,
    progress: &Arc<SourceProgress>,
    source_volume: &Arc<dyn Volume>,
    folder: &AppPath,
    node: Option<NodeId>,
) {
    let why = NotLanded::because(SkipReason::Protected);
    // As the transfer's own scan counted it, OS junk included or not.
    let boundary = ScanBoundary::silent()
        .stopping_at(ScanStop::new(Arc::clone(state) as Arc<dyn ScanStopSignal>))
        .leaving_out(state.leaves_out());
    let (volumes, folders) = ([source_volume], [folder.to_owned()]);
    let counting = through_outages(state, &volumes, || {
        source_volume.scan_for_copy_batch_with_boundary(&folders, &boundary)
    });
    let counted = async {
        tokio::select! {
            biased;
            () = state.stop_work.cancelled() => None,
            counted = crate::rt::time::timeout(COUNT_FOR, counting) => counted.ok(),
        }
    };
    let (files, bytes, held) = match pool.drive(counted).await {
        Some(Ok(scan)) => {
            let found = scan.aggregate;
            (found.file_count, found.total_bytes, Some(found.file_count as u64))
        }
        // It stays either way; only its count is missing, which the list says.
        Some(Err(e)) => {
            log::warn!(
                "merge: couldn't count the folder left out {}: {}",
                LogPrivate::path(folder),
                LogError(&e)
            );
            (0, 0, None)
        }
        None => (0, 0, None),
    };
    state
        .skips
        .record_folder(failed_path_text(folder), SkipCause::Protected, held);
    created.record_skipped_subtree(folder.to_owned(), files, why);
    progress.skip_leaves(files, bytes, node, why);
}
