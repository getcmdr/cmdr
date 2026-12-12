//! Comparing a clash's two files byte for byte: on request while the person
//! decides (`Operations::compare_conflict`), and before anyone is asked when
//! the operation skips identical files (`skip_identical`).
//!
//! The bytes are `cmdr_fs::volume::content_compare`'s to read; this is what the
//! engine adds around them:
//!
//! - **The sides are the slot's, kept privately** ([`ClashReadSides`]): a
//!   resolver arms a comparable clash with its two readable files
//!   (`ConflictSlot::arm_with`), and ❌ never puts them on the wire. Only
//!   two plain files are comparable: never a folder, a link, an archive edit,
//!   or a refused name.
//! - **A requested comparison runs on the host's runtime**, ❌ never in the
//!   caller's future, and belongs to its clash: answering, abandoning, or
//!   cancelling the clash or its operation stops it (`CompareCell::cancel`),
//!   and its verdict is kept in the slot for a reader that arrives late.
//! - **Skip identical compares only what could be identical**: two plain files
//!   whose sizes are known and equal ([`identical_candidate`](super::conflict_compare_cell::identical_candidate)). A pause stops
//!   the comparison and starts it again after the park; a cancel ends it with
//!   no verdict.
//!
//! Decisions: `DETAILS.md` § "Comparing a clash's files".

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::rt::Runtime;
use cmdr_fs::volume::EntryKind;
use cmdr_fs::volume::content_compare::{CompareSide, ContentVerdict, compare_files};
use cmdr_operation_log::types::OperationId;
use tokio_util::sync::CancellationToken;

use super::Operations;
use super::conflict_compare_cell::{ClashFile, ClashReadSides, CompareTicket, readable_sides};
use super::event_sinks::OperationEventSink;
use super::state::WriteOperationState;
use super::types::{
    CompareRefusal, CompareStarted, ConflictCompareStatus, ConflictCompareVerdict, ConflictId, TransferRole,
    WriteConflictCompareProgressEvent, WriteConflictComparedEvent,
};

/// A local clash's two ends as the local resolver stat'd them, for the files a
/// comparison reads.
pub(crate) struct LocalClash<'a> {
    /// The source and its stat (which follows links).
    pub(crate) source: (&'a std::path::Path, Option<&'a std::fs::Metadata>),
    /// The destination, its `symlink_metadata` (the entry itself), and its stat.
    pub(crate) destination: (
        &'a std::path::Path,
        Option<&'a std::fs::Metadata>,
        Option<&'a std::fs::Metadata>,
    ),
    /// Whether what arrives is a leaf (a file or a link), as the caller knows.
    pub(crate) incoming_leaf: bool,
    /// The volume each end is on (`OpScope::local_ids_for`).
    pub(crate) volume_ids: (&'a str, &'a str),
}

impl LocalClash<'_> {
    /// Both files, readable through their volumes, when both are plain files:
    /// ❌ never a link on either side (the engine carries a link as itself, so
    /// its target's bytes say nothing), a folder, or a volume this host can't
    /// name. A name that isn't Unicode text reads by its lossless escape.
    #[cfg(not(target_family = "wasm"))]
    pub(crate) fn readable_sides(&self, state: &WriteOperationState) -> Option<ClashReadSides> {
        use std::fs;
        let (source, source_meta) = self.source;
        let (dest, dest_entry, dest_meta) = self.destination;
        let source_is_file =
            self.incoming_leaf && fs::symlink_metadata(source).is_ok_and(|entry| entry.file_type().is_file());
        let dest_is_file = dest_entry.is_some_and(|entry| entry.file_type().is_file());
        if !(source_is_file && dest_is_file) {
            return None;
        }
        let volumes = state.scope().host().volumes();
        let file = |id: &str, path: &std::path::Path, meta: Option<&fs::Metadata>| {
            Some(ClashFile {
                volume: volumes.get(id)?,
                path: AppPathBuf::from_native(path).ok()?,
                size: meta.map(fs::Metadata::len),
            })
        };
        readable_sides(
            (EntryKind::File, file(self.volume_ids.0, source, source_meta)?),
            (EntryKind::File, file(self.volume_ids.1, dest, dest_meta)?),
        )
    }

    /// The browser runs no local engine.
    #[cfg(target_family = "wasm")]
    pub(crate) fn readable_sides(&self, _state: &WriteOperationState) -> Option<ClashReadSides> {
        None
    }
}

/// Compares a clash's two files. `None` when `cancel` fired first.
pub(crate) async fn compare_clash_files(
    sides: &ClashReadSides,
    runtime: &Runtime,
    cancel: &CancellationToken,
    on_bytes: &(dyn Fn(u64) + Sync),
) -> Option<ConflictCompareVerdict> {
    if cancel.is_cancelled() {
        return None;
    }
    if let (Some(source), Some(destination)) = (sides.source.size, sides.destination.size)
        && source != destination
    {
        return Some(ConflictCompareVerdict::Differs);
    }
    let verdict = compare_files(
        (&sides.source.volume, &sides.source.path),
        (&sides.destination.volume, &sides.destination.path),
        sides.shared_size(),
        runtime,
        cancel,
        on_bytes,
    )
    .await?;
    Some(match verdict {
        ContentVerdict::Same => ConflictCompareVerdict::Same,
        ContentVerdict::Differs => ConflictCompareVerdict::Differs,
        ContentVerdict::Unreadable(CompareSide::Left) => ConflictCompareVerdict::Unreadable {
            side: TransferRole::Source,
        },
        ContentVerdict::Unreadable(CompareSide::Right) => ConflictCompareVerdict::Unreadable {
            side: TransferRole::Destination,
        },
    })
}

/// Whether skip identical applies to this operation's next clash: its config
/// asked for it, or a person latched it on an answer.
pub(crate) fn skip_identical_on(configured: bool, latched: bool) -> bool {
    configured || latched
}

/// The comparison skip identical runs before anyone is asked: `Some(true)` when
/// the files are identical, `Some(false)` when not (or a side can't be read:
/// the clash then goes on to the person or the policy, ❌ never a skip), and
/// `None` when the operation stopped.
///
/// A pause stops the comparison and parks; the comparison starts over on
/// resume. The bytes read are a check, not a transfer, so they move no
/// progress counter.
pub(crate) async fn identical_for_skip(state: &WriteOperationState, sides: &ClashReadSides) -> Option<bool> {
    let runtime = state.scope().host().runtime();
    loop {
        if state.stop_or_park_async().await {
            return None;
        }
        let cancel = state.stop_work.child_token();
        let compared = tokio::select! {
            biased;
            verdict = compare_clash_files(sides, &runtime, &cancel, &|_| {}) => Some(verdict),
            // Dropping the comparison here is safe: it waits only on channels,
            // and every read runs on in its own task to its own end.
            () = state.pause_gate.until_paused() => None,
        };
        cancel.cancel();
        match compared {
            Some(Some(verdict)) => return Some(verdict == ConflictCompareVerdict::Same),
            // Stopped mid-comparison.
            Some(None) => return None,
            // Paused: park at the loop's top, then compare again.
            None => {}
        }
    }
}

/// [`identical_for_skip`] for the local engine, whose resolver runs on a
/// blocking thread: blocks it on the host's runtime, which a blocking-pool
/// thread may.
#[cfg(not(target_family = "wasm"))]
pub(crate) fn identical_for_skip_blocking(state: &WriteOperationState, sides: &ClashReadSides) -> Option<bool> {
    state
        .scope()
        .host()
        .runtime()
        .block_on(identical_for_skip(state, sides))
}

/// The browser runs no local engine, so nothing reaches this there.
#[cfg(target_family = "wasm")]
pub(crate) fn identical_for_skip_blocking(_state: &WriteOperationState, _sides: &ClashReadSides) -> Option<bool> {
    Some(false)
}

// ============================================================================
// The public verbs
// ============================================================================

/// How often a requested comparison may report its progress.
const PROGRESS_INTERVAL: Duration = Duration::from_millis(200);

impl Operations {
    /// Compares the two files of `conflict_id`, the clash `operation_id` is
    /// parked on, while the person decides. Returns at once: the work runs on
    /// the host's runtime and reports through `events`
    /// (`write-conflict-compare-progress`, then one `write-conflict-compared`).
    ///
    /// Answering, abandoning, or cancelling the clash or the operation stops
    /// it (verdict `Cancelled`). The verdict is kept with the clash
    /// ([`Self::pending_conflict_compare`]) until it's answered.
    pub fn compare_conflict(
        &self,
        events: Arc<dyn OperationEventSink>,
        operation_id: &OperationId,
        conflict_id: ConflictId,
    ) -> Result<CompareStarted, CompareRefusal> {
        let state = self
            .registry()
            .get(operation_id)
            .ok_or(CompareRefusal::UnknownOperation)?;
        let ticket = state.conflict_slot.begin_compare(conflict_id)?;
        let total_bytes = ticket.sides.shared_size();
        log::info!("compare_conflict: op={operation_id} clash={conflict_id:?}: comparing");
        let runtime = state.scope().host().runtime();
        let task = run_compare(
            state,
            events,
            operation_id.to_string(),
            conflict_id,
            ticket,
            runtime.clone(),
        );
        // Detached: the comparison ends on its own, or on its ticket's cancel.
        drop(runtime.spawn(task));
        Ok(CompareStarted { total_bytes })
    }

    /// Stops comparing the files of `conflict_id`. `true` when a comparison was
    /// running; its `write-conflict-compared` then says `Cancelled`.
    pub fn cancel_conflict_compare(&self, operation_id: &OperationId, conflict_id: ConflictId) -> bool {
        self.registry()
            .get(operation_id)
            .is_some_and(|state| state.conflict_slot.cancel_compare(conflict_id))
    }

    /// Where comparing the files of the clash `operation_id` is parked on
    /// stands, for a reader that arrives after the events (`cmdr://state`).
    /// `None` when nothing is pending or it was never compared.
    pub fn pending_conflict_compare(&self, operation_id: &OperationId) -> Option<ConflictCompareStatus> {
        self.registry().get(operation_id)?.conflict_slot.compare_status()
    }
}

/// One requested comparison, start to verdict.
async fn run_compare(
    state: Arc<WriteOperationState>,
    events: Arc<dyn OperationEventSink>,
    operation_id: String,
    conflict_id: ConflictId,
    ticket: CompareTicket,
    runtime: Runtime,
) {
    let total_bytes = ticket.sides.shared_size();
    let compared = AtomicU64::new(0);
    let last_report = std::sync::Mutex::new(None::<crate::rt::Instant>);
    let on_bytes = |bytes: u64| {
        let so_far = compared.fetch_add(bytes, Ordering::Relaxed) + bytes;
        let mut last = last_report.lock_ignore_poison();
        let due = last.is_none_or(|at| crate::rt::since(at) >= PROGRESS_INTERVAL);
        if !due {
            return;
        }
        *last = Some(crate::rt::now());
        drop(last);
        state.conflict_slot.compare_progress(conflict_id, ticket.run, so_far);
        events.emit_conflict_compare_progress(WriteConflictCompareProgressEvent {
            operation_id: operation_id.clone(),
            conflict_id,
            bytes_compared: so_far,
            total_bytes,
        });
    };
    let verdict = compare_clash_files(&ticket.sides, &runtime, &ticket.cancel, &on_bytes)
        .await
        .unwrap_or(ConflictCompareVerdict::Cancelled);
    state
        .conflict_slot
        .compare_progress(conflict_id, ticket.run, compared.load(Ordering::Relaxed));
    state.conflict_slot.settle_compare(conflict_id, ticket.run, verdict);
    log::info!("compare_conflict: op={operation_id} clash={conflict_id:?}: {verdict:?}");
    events.emit_conflict_compared(WriteConflictComparedEvent {
        operation_id,
        conflict_id,
        verdict,
    });
}

#[cfg(test)]
#[path = "conflict_compare_tests.rs"]
mod tests;
