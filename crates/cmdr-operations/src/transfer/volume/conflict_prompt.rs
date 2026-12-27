//! The question one clash between volumes puts to a person: what the prompt shows, the wait for
//! the answer, and what the answer comes to. When to ask, and what the answer then does, is
//! `conflict.rs`'s.

use std::sync::Arc;

use super::super::super::conflict::{
    ApplyToAll, ClashKind, answered_resolution_for_clash, apply_to_all_effective, record_answer,
};
use super::super::super::conflict_compare::{self, ClashCompare};
use super::super::super::event_sinks::OperationEventSink;
use super::super::super::look_alike::is_look_alike_clash_at;
use super::super::super::state::WriteOperationState;
use super::super::super::types::{ConflictResolution, KnownSize, WriteConflictEvent, WriteConflictResolvedEvent};
use super::conflict_conditional::reduce_volume_conditional_resolution;
use super::transfer_error::{PathRole, PathedVolumeError, failed_path_text};
use cmdr_fs::app_path::AppPath;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::volume::{Volume, VolumeError};
use cmdr_operation_log::types::OperationId;

/// The clash a prompt is about, as `conflict.rs::decide_volume_conflict` read it.
pub(super) struct PromptedClash<'a> {
    pub(super) source: (&'a Arc<dyn Volume>, &'a AppPath),
    pub(super) dest: (&'a Arc<dyn Volume>, &'a AppPath),
    pub(super) kind: ClashKind,
    pub(super) source_is_directory: bool,
    pub(super) destination_is_directory: bool,
    pub(super) source_size_hint: Option<u64>,
    pub(super) dest_size_hint: Option<u64>,
}

/// Asks what to do with `clash` and answers the resolution to carry out, conditionals already
/// reduced; an "...all" answer that came while this task queued settles it with no prompt.
///
/// ❗ The caller holds `state.conflict_dispatch_lock` across this call AND across carrying the
/// answer out.
pub(super) async fn ask_a_person(
    clash: PromptedClash<'_>,
    events: &dyn OperationEventSink,
    operation_id: &OperationId,
    state: &Arc<WriteOperationState>,
    apply_to_all: &std::sync::Mutex<ApplyToAll>,
) -> Result<ConflictResolution, PathedVolumeError> {
    let PromptedClash {
        source: (source_volume, source_app),
        dest: (dest_volume, dest_app),
        kind,
        source_is_directory,
        destination_is_directory,
        source_size_hint,
        dest_size_hint,
    } = clash;

    // Cancel check, load-bearing: on cancel, dropping the oneshot sender
    // unblocks only the ONE task currently awaiting `rx`. A task parked on
    // the dispatch mutex would otherwise acquire it next and emit a fresh
    // `write-conflict` that no one will ever answer (the dialog is tearing
    // down) — a hang. Bail with `Cancelled` before emitting anything.
    if state.work_stopped() {
        return Err(cancelled_at(dest_app));
    }

    // Re-check the latch under the lock. While this task waited on the
    // mutex, the task ahead of it may have answered with an "…all" choice
    // that resolves this clash too. If so, apply that resolution without
    // prompting — the queued prompt silently collapses.
    let latched_meanwhile = apply_to_all_effective(&apply_to_all.lock_ignore_poison(), kind);
    if let Some(saved) = latched_meanwhile {
        // A carry stops exactly where it would have on the up-front
        // lookup: honoured across types when it was answered for this
        // shape, refused when it is a same-kind policy reaching over.
        // `Skip` needs no reduction, but running it through keeps the
        // one path.
        let saved = saved.at(kind, LogPrivate::path(dest_app));
        let effective = reduce_volume_conditional_resolution(
            state,
            saved,
            source_volume,
            source_app,
            dest_volume,
            dest_app,
            source_size_hint,
            dest_size_hint,
        )
        .await?;
        return Ok(effective);
    }

    // Need to prompt user - gather metadata for the conflict event.
    // Source size: the pre-flight scan hint is authoritative for both
    // file and folder sources. Surface it opportunistically — `None`
    // ("unknown") when no hint reached us (the same-volume move fast
    // path runs no pre-flight scan), which the FE renders as
    // `(unknown)`, mirroring the destination side.
    let source_size: Option<u64> = source_size_hint;

    // Pull mtimes via `get_metadata` so the per-file conflict dialog
    // can render its "(newer)" / "(older)" annotations on volume copies
    // (MTP, SMB) the same way it does on local-FS. Both sides may
    // legitimately return `None` (SMB servers vary on `modified_at`);
    // we surface that as `None` and the FE simply omits the annotation.
    //
    // Fired only on the Stop path (user-prompted), so the extra two
    // round-trips never run for Skip / Overwrite / Rename / conditional
    // policies. Each is bounded by the time the user takes to click,
    // so the cost is invisible.
    let source_modified: Option<i64> = source_volume
        .get_metadata(source_app)
        .await
        .ok()
        .and_then(|m| m.modified_at)
        .map(|s| s as i64);
    let destination_meta = dest_volume.get_metadata(dest_app).await.ok();
    let destination_modified: Option<i64> = destination_meta.as_ref().and_then(|m| m.modified_at).map(|s| s as i64);

    // Destination size: the caller's hint when it has one, else the
    // stat just above (free — it's the same round-trip the mtime needs).
    // A folder destination has no meaningful size, so it stays `None`
    // and the FE renders "(unknown)", mirroring the source side.
    //
    // ❗ NEVER fabricate a `0` for a missing hint. A deep-merge child
    // carries no dest hint, so a fabricated `0` told the user "Existing:
    // 0 bytes" about a file with content — and, because the answer below
    // feeds `reduce_volume_conditional_resolution`, made every
    // destination look smaller than the incoming file, silently turning
    // "Overwrite all smaller" into an unconditional overwrite. `None` is
    // the honest unknown, and it reduces to Skip.
    let dest_size: Option<u64> = if destination_is_directory {
        None
    } else {
        dest_size_hint.or_else(|| destination_meta.as_ref().and_then(|m| m.size))
    };
    let destination_is_newer = matches!((source_modified, destination_modified), (Some(s), Some(d)) if d > s);
    // Collapse to `None` when either side is unknown.
    let size_difference = match (dest_size, source_size) {
        (Some(d), Some(s)) => Some(d as i64 - s as i64),
        _ => None,
    };

    let compare = if source_is_directory || destination_is_directory {
        ClashCompare::default()
    } else {
        ClashCompare::of_volumes(state, (source_volume, source_app), (dest_volume, dest_app)).await
    };

    // Arm the conflict slot BEFORE emitting the event. A responder (the
    // FE's `resolve_write_conflict`, or a test responder sink that
    // answers inside its `emit_conflict` callback) can only answer a
    // conflict it has observed; if the event reached it before the slot
    // was armed, its answer would land on nothing and the op's
    // `rx.await` below would hang. Arming first makes the sender
    // available the instant the event is in the responder's hands.
    //
    // Arming also mints this clash's id and builds the event around it,
    // so the question the slot holds and the one on the wire are the
    // same value: an answer has to name that id, and one meant for a
    // clash this operation has already left behind can't decide the
    // next one.
    let (tx, rx) = tokio::sync::oneshot::channel();
    let event = state
        .conflict_slot
        .arm_comparing(tx, compare.files, |conflict_id| WriteConflictEvent {
            operation_id: operation_id.to_string(),
            conflict_id,
            source_path: failed_path_text(source_app),
            destination_path: failed_path_text(dest_app),
            source_size: source_size.map(|bytes| KnownSize::Exact { bytes }),
            destination_size: dest_size.map(|bytes| KnownSize::Exact { bytes }),
            source_modified,
            destination_modified,
            destination_is_newer,
            size_difference,
            source_is_directory,
            destination_is_directory,
            destination_is_look_alike: is_look_alike_clash_at(source_app, dest_app),
            refused_name: None,
            compare_volumes: compare.volumes,
            comparing: false,
        });

    if state.withdraw_question_if_stopped() {
        return Err(cancelled_at(dest_app));
    }

    // Say that the operation has parked on a person, before the prompt
    // goes out and while the slot is armed. A concurrent copy usually
    // has other tasks still emitting, but a serial one (MTP, a
    // single-file copy) goes as quiet as a local one does, and the same
    // frozen speed sits on screen. Local twin: `../../conflict.rs`.
    state.announce_human_wait(events);

    let event_conflict_id = event.conflict_id;
    events.emit_conflict(event);
    conflict_compare::start(state, operation_id, event_conflict_id);

    // Wait for user to call resolve_write_conflict.
    match rx.await {
        Ok(response) => {
            // The wait is over, and this tick is what puts the speed back.
            state.announce_human_wait(events);
            // And this clash is over, for every surface showing it, not
            // only the one whose own call returned. Local twin:
            // `../../conflict.rs`.
            events.emit_conflict_resolved(WriteConflictResolvedEvent {
                operation_id: operation_id.to_string(),
                conflict_id: event_conflict_id,
            });
            // Save the original (unreduced) variant under the right bucket so
            // subsequent clashes re-evaluate the conditional variants against
            // their own metadata. Recording also flips the "first-clash"
            // flag whether or not the user picked an apply-to-all option, so
            // a later file→folder "* all" choice won't be considered "first"
            // if a regular clash happened earlier in this op, and reports a
            // latched policy to every window.
            record_answer(
                state,
                &mut apply_to_all.lock_ignore_poison(),
                kind,
                response.resolution,
                response.apply_to_all,
            );
            // Hold the answer to what it can consent to at this shape
            // before the conditional reduction, which across types
            // would be comparing against a directory. Local twin:
            // `../../conflict.rs`.
            let answered = answered_resolution_for_clash(response.resolution, kind, LogPrivate::path(dest_app));
            let effective = reduce_volume_conditional_resolution(
                state,
                answered,
                source_volume,
                source_app,
                dest_volume,
                dest_app,
                source_size,
                dest_size,
            )
            .await?;
            Ok(effective)
        }
        // Sender dropped = operation cancelled
        Err(_) => Err(cancelled_at(dest_app)),
    }
}

/// The cancel that ended a clash, as the walk and the drivers expect it:
/// `VolumeError::Cancelled`, which the post-loop reclassifies as a cancel.
fn cancelled_at(dest_path: &AppPath) -> PathedVolumeError {
    PathedVolumeError::new(
        PathRole::Destination,
        dest_path,
        VolumeError::Cancelled("Operation cancelled by user".into()),
    )
}
