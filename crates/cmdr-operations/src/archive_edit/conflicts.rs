//! How a copy/move-into collision with an existing archive entry resolves: either
//! a pre-resolved policy applied non-interactively, or an interactive Stop-mode
//! prompt (storing the oneshot sender BEFORE the emit, honoring the shared
//! `ApplyToAll` latch). Also the conflict-policy comparison helpers the planner
//! enacts a resolution with (strict conditional overwrite, unique-name generation).

use std::path::Path;
use std::sync::Arc;

use uuid::Uuid;

use super::super::OperationEventSink;
use super::super::conflict::{
    ApplyToAll, ClashKind, IncomingItem, answered_resolution_for_clash, apply_to_all_effective, apply_to_all_record,
    resolution_for_clash,
};
use super::super::look_alike::is_look_alike_clash_at;
use super::super::state::{ConflictResolutionResponse, WriteOperationState};
use super::super::types::{ConflictResolution, KnownSize, WriteConflictEvent, WriteConflictResolvedEvent};
use super::edit_error::EditError;
use cmdr_archive::ArchiveIndex;
use cmdr_fs::app_path::{AppPathBuf, RelativeAppPath};
use cmdr_fs::log_private::LogPrivate;

/// How a copy/move-into resolves collisions with existing archive entries.
pub(super) enum ConflictMode<'a> {
    /// A pre-resolved policy applied to every collision, no prompt. `Stop` in this
    /// mode is a hard `DestinationExists` (the interactive path handles real Stop).
    Policy(ConflictResolution),
    /// Interactive per-file prompting (the FE's Stop UX): each file collision emits
    /// a `write-conflict` and blocks on the user's answer, honoring the shared
    /// `ApplyToAll` latch. Dir-over-dir collisions never reach here (they merge
    /// silently); a dir meeting an archive FILE does.
    Interactive {
        events: &'a dyn OperationEventSink,
        operation_id: &'a str,
        state: &'a Arc<WriteOperationState>,
        apply_to_all: &'a mut ApplyToAll,
    },
}

/// One clash between something arriving and an archive entry (or a name this
/// changeset already claims) at `inner`.
#[derive(Clone, Copy)]
pub(super) struct ArchiveClash<'a> {
    /// The inner path both sides want.
    pub(super) inner: &'a str,
    /// The local source arriving there.
    pub(super) src_path: &'a Path,
    pub(super) incoming: IncomingItem,
    /// Whether what's at `inner` is a folder: the item this batch already
    /// planned there when there is one, else the archive entry.
    pub(super) destination_is_directory: bool,
    /// The local source this batch already planned at `inner`, when an earlier
    /// item in it claimed the name: that's what the archive will hold there,
    /// so the prompt shows its facts and a conditional compares against it.
    pub(super) planned_source: Option<&'a Path>,
}

/// Produces the concrete resolution for a collision. `Policy` returns its fixed
/// choice; `Interactive` consults the `ApplyToAll` latch and otherwise prompts the
/// user (storing the oneshot sender BEFORE emitting `write-conflict`, then blocking
/// on the answer — the Stop-mode ordering must-know).
///
/// Every route goes through `resolution_for_clash`, so an `Overwrite` variant
/// never deletes an archive DIRECTORY that a file happens to share a name with
/// unless a person answered a plain Overwrite on a prompt for that shape — the
/// answer itself, or the "* all" carry it latched. Same rule as the local-FS
/// and cross-volume engines.
///
/// Both directions arrive here: a file meeting an archive folder, and a folder
/// meeting an archive FILE, which the zip can't hold side by side (every reader
/// drops an entry whose parent is a file). Folder-over-folder never does: it
/// merges silently, the app-wide rule.
pub(super) fn resolve_effective(
    mode: &mut ConflictMode<'_>,
    clash: ArchiveClash<'_>,
    archive_path: &Path,
    index: &ArchiveIndex,
) -> Result<ConflictResolution, EditError> {
    let inner = clash.inner;
    let kind = ClashKind::of(clash.incoming, Some(clash.destination_is_directory));
    match mode {
        ConflictMode::Policy(c) => Ok(resolution_for_clash(None, *c, kind, LogPrivate::path(inner))),
        ConflictMode::Interactive {
            events,
            operation_id,
            state,
            apply_to_all,
        } => {
            if let Some(saved) = apply_to_all_effective(apply_to_all, kind) {
                return Ok(saved.at(kind, LogPrivate::path(inner)));
            }
            let response = prompt_archive_conflict(*events, operation_id, state, index, clash, archive_path)?;
            apply_to_all_record(apply_to_all, kind, response.resolution, response.apply_to_all);
            Ok(answered_resolution_for_clash(
                response.resolution,
                kind,
                LogPrivate::path(inner),
            ))
        }
    }
}

/// Emits a `write-conflict` for an in-archive file collision and blocks on the
/// user's answer. Stores the oneshot sender BEFORE the emit (a responder can only
/// answer a conflict it has observed; emit-first races the take and hangs the
/// recv). A dropped sender (cancel) surfaces as `EditError::Cancelled`.
fn prompt_archive_conflict(
    events: &dyn OperationEventSink,
    operation_id: &str,
    state: &Arc<WriteOperationState>,
    index: &ArchiveIndex,
    clash: ArchiveClash<'_>,
    archive_path: &Path,
) -> Result<ConflictResolutionResponse, EditError> {
    let ArchiveClash {
        inner,
        src_path,
        incoming,
        destination_is_directory,
        planned_source,
    } = clash;
    let source_is_directory = incoming == IncomingItem::Directory;
    let (dest_size, dest_modified) = destination_facts(index, inner, planned_source, destination_is_directory);
    let (source_size, source_modified) = local_facts(src_path, source_is_directory);
    let destination_is_newer = matches!((source_modified, dest_modified), (Some(s), Some(d)) if d > s);
    let size_difference = match (dest_size, source_size) {
        (Some(d), Some(s)) => Some(d as i64 - s as i64),
        _ => None,
    };

    // Store the sender BEFORE the emit (see doc comment); released as the
    // statement ends, never held across the emit or the blocking recv. Arming
    // mints this clash's id and builds the event around it, and the answer has
    // to name that id back.
    let destination = destination_in_archive(archive_path, inner);
    let (tx, rx) = tokio::sync::oneshot::channel();
    let event = state.conflict_slot.arm(tx, |conflict_id| WriteConflictEvent {
        operation_id: operation_id.to_string(),
        conflict_id,
        source_path: crate::wire_paths::engine_text(src_path),
        destination_path: destination.text.clone(),
        source_size: source_size.map(|bytes| KnownSize::Exact { bytes }),
        destination_size: dest_size.map(|bytes| KnownSize::Exact { bytes }),
        source_modified,
        destination_modified: dest_modified,
        destination_is_newer,
        size_difference,
        source_is_directory,
        destination_is_directory,
        destination_is_look_alike: destination
            .path
            .as_deref()
            .zip(crate::wire_paths::engine_app(src_path).ok())
            .is_some_and(|(destination, source)| is_look_alike_clash_at(&source, destination)),
        refused_name: None,
        compare_volumes: None,
        comparing: false,
    });

    let conflict_id = event.conflict_id;
    if state.withdraw_question_if_stopped() {
        return Err(EditError::Cancelled);
    }
    // Both edges of the wait, over the planning walk's own tick (`copy_into_plan.rs`).
    state.announce_human_wait(events);
    events.emit_conflict(event);

    // Blocking recv: the planner runs on the blocking pool (like the local-FS Stop
    // path), so parking this thread on the oneshot is correct. A dropped sender
    // (cancel) returns `Err` → `Cancelled`.
    let response = rx.blocking_recv().map_err(|_| EditError::Cancelled)?;
    state.announce_human_wait(events);
    // Answered, so every surface showing this clash can take it down — including
    // the ones that answered nothing. Only on `Ok`: a cancel leaves no answer,
    // and the operation going away is what clears the prompt there.
    events.emit_conflict_resolved(WriteConflictResolvedEvent {
        operation_id: operation_id.to_string(),
        conflict_id,
    });
    Ok(response)
}

/// A local item's size and modified time (Unix seconds). A folder's `len()`
/// is its inode's own size, which says nothing about what's in it, so a folder
/// has no size rather than a wrong one.
/// Where a clash lands, for its prompt: the local archive's app path with the inner path's
/// names joined typed, so the text is the archive's own spelling plus `/name` on every OS
/// (a `Path::join` leaned on Windows reading the inner `/` as a separator).
struct ArchiveDestination {
    /// `None` when the archive has no app path or the inner path no typed join takes.
    path: Option<AppPathBuf>,
    /// The event's text: the path's wire spelling, else the archive's text and the inner path.
    text: String,
}

fn destination_in_archive(archive_path: &Path, inner: &str) -> ArchiveDestination {
    let path = crate::wire_paths::engine_app(archive_path).ok().and_then(|archive| {
        let rel = RelativeAppPath::new(inner.trim_matches('/')).ok()?;
        archive.join_relative(rel).ok()
    });
    let text = path.as_ref().map_or_else(
        || {
            format!(
                "{}/{}",
                crate::wire_paths::engine_text(archive_path),
                inner.trim_start_matches('/')
            )
        },
        |path| path.wire().into_owned(),
    );
    ArchiveDestination { path, text }
}

fn local_facts(path: &Path, is_directory: bool) -> (Option<u64>, Option<i64>) {
    let meta = cmdr_fs::disk::metadata(path).ok();
    let size = meta.as_ref().filter(|_| !is_directory).map(std::fs::Metadata::len);
    let modified = meta
        .as_ref()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64);
    (size, modified)
}

/// The size and modified time of what's at `inner`: the item this batch
/// planned there when there is one (what the archive will hold), else the
/// archive entry.
fn destination_facts(
    index: &ArchiveIndex,
    inner: &str,
    planned_source: Option<&Path>,
    is_directory: bool,
) -> (Option<u64>, Option<i64>) {
    match planned_source {
        Some(planned) => local_facts(planned, is_directory),
        None => {
            let node = index.get(inner);
            (
                node.as_ref().and_then(|n| n.size),
                node.as_ref().and_then(|n| n.modified),
            )
        }
    }
}

/// Whether a conditional policy overwrites what's at `inner` (the batch's
/// planned file there, else the archive entry): `OverwriteSmaller` only when
/// the destination is strictly smaller than the source, `OverwriteOlder` only
/// when the destination is strictly older. Missing metadata never overwrites
/// (strict comparison, matching the local-FS conflict reducer).
pub(super) fn conditional_overwrites(
    conflict: ConflictResolution,
    index: &ArchiveIndex,
    inner: &str,
    src_path: &Path,
    planned_source: Option<&Path>,
) -> bool {
    let (dest_size, dest_modified) = destination_facts(index, inner, planned_source, false);
    let (src_size, src_modified) = local_facts(src_path, false);
    match conflict {
        ConflictResolution::OverwriteSmaller => matches!((dest_size, src_size), (Some(d), Some(s)) if d < s),
        ConflictResolution::OverwriteOlder => matches!((dest_modified, src_modified), (Some(d), Some(s)) if d < s),
        _ => false,
    }
}

/// Finds a unique inner path by appending ` (1)`, ` (2)`, … before the extension,
/// avoiding both existing archive entries and the paths `is_planned` claims.
///
/// Deliberately its own numbering rather than `unique_name::NameCandidates`: that
/// walks candidates as a `Path` on a filesystem, this works
/// on a slash-joined inner-path string that has to split its own stem and
/// extension and check an `ArchiveIndex` plus a planned set. It also doesn't
/// continue a trailing ` (N)` sequence. Sharing would mean widening the shared
/// helpers to a string-and-index shape for one caller; if archive numbering ever
/// needs to match the filesystem's, `split_sequence` is the piece to reach for.
pub(super) fn find_unique_inner(inner: &str, index: &ArchiveIndex, is_planned: impl Fn(&str) -> bool) -> String {
    let (stem, ext) = match inner.rsplit_once('.') {
        // Keep an extension only when there's a stem before the dot (not a dotfile).
        Some((stem, ext)) if !stem.rsplit('/').next().unwrap_or(stem).is_empty() => {
            (stem.to_string(), format!(".{ext}"))
        }
        _ => (inner.to_string(), String::new()),
    };
    for n in 1..=9999 {
        let candidate = format!("{stem} ({n}){ext}");
        if !index.exists(&candidate) && !is_planned(&candidate) {
            return candidate;
        }
    }
    // Astronomically unlikely; fall back to a uuid suffix so we never loop forever.
    format!("{stem} ({}){ext}", Uuid::new_v4())
}

#[cfg(test)]
#[path = "prompt_cancel_tests.rs"]
mod prompt_cancel_tests;
