//! A delete or trash of an item that's already gone counts as done.
//!
//! The person asked for the item not to be there, and it isn't: something else
//! (another app, a sync client, a script) moved or deleted it first, often while
//! the pane still showed it (ERR-X84HN). So before the walk, each top-level
//! source gets ONE existence probe, and a gone one is dropped from the batch,
//! reported `Skipped` with `source_removed: true`, and counted on the completion
//! event's `already_gone`. ❌ Never a `SourceNotFound` failure: nothing went
//! wrong, and a failure there auto-sent an error report for a non-event.
//!
//! Only a POSITIVE absence counts: a local source through the queue check's
//! probe (`queued_sources.rs`), a volume source through the walk's own
//! top-level probe, whose answer the walk then reuses (`split_on`). A source that can't be looked at (permission, a
//! dropped share) stays in the batch for the engine, whose typed error says what
//! really happened. "We couldn't look" is not "it's gone".
//!
//! ❗ On a mounted share or a USB stick `NotFound` isn't absence by itself: a file whose own
//! lookup finds nothing can still be there. Its folder's listing tells the two apart, and it's
//! kept out of the batch as unreached (`crate::out_of_reach`), ❌ never counted as done.
//!
//! It runs BEFORE the source binding and the queue check, so a queued delete
//! whose items left meanwhile completes instead of asking "delete the rest?"
//! about items whose absence is the goal. The scan wait before it steps past a
//! preview that found a source missing (`scan_bridge::MissingSource`), so this
//! probe gets the last word (ERR-7YG5T).

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use cmdr_fs::app_path::AppPathBuf;

use super::super::event_sinks::{OperationEventSink, SinkDecorator};
use super::super::source_entry::SourceEntry;
use super::super::state::WriteOperationState;
use super::super::types::{
    AlreadyGone, SourceItemOutcome, WriteCompleteEvent, WriteOperationType, WriteSourceItemDoneEvent,
};
use cmdr_fs::listed_once::is_listed;
use cmdr_fs::log_private::{LogPrivate, LogText};
use cmdr_fs::volume::{Volume, VolumeError};

use super::super::transfer::volume::{failed_path_text, label_of};
use super::outage::Listed;
use super::volume_scan::top_level_entry;

/// The positions in `sources` still there, plus what the probe found gone.
pub(crate) struct GoneSplit {
    /// Positions of the sources the operation still has to handle, in order.
    pub kept: Vec<usize>,
    /// What the completion event reports, or `None` when nothing was gone.
    pub already_gone: Option<AlreadyGone>,
}

/// What one probe of a source answered.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Probed {
    /// There, or nothing could tell: the engine's to handle.
    Kept,
    /// Positively absent.
    Gone,
    /// Its folder lists it, and no lookup finds it.
    Unreached,
}

impl GoneSplit {
    /// The items at `kept`, in order. Positional, so a parallel list (trash's
    /// item sizes) filters through it too.
    pub(crate) fn select<T: Clone>(&self, items: &[T]) -> Vec<T> {
        self.kept
            .iter()
            .filter_map(|position| items.get(*position).cloned())
            .collect()
    }
}

/// Splits a LOCAL batch, announcing each gone source as it goes. `entries` is the
/// start's one read of each source (`preflight.rs`), in `sources` order.
pub(crate) fn split_local(
    state: &WriteOperationState,
    events: &dyn OperationEventSink,
    operation_id: &str,
    sources: &[PathBuf],
    entries: &[SourceEntry],
) -> GoneSplit {
    let probed: Vec<Probed> = (sources.iter().zip(entries))
        .map(|(source, entry)| match entry.is_gone() {
            false => Probed::Kept,
            true if is_listed(source) => Probed::Unreached,
            true => Probed::Gone,
        })
        .collect();
    let named = |source: &PathBuf| GoneName {
        shown: crate::wire_paths::engine_text(source),
        name: display_name(source),
    };
    finish_split(state, events, operation_id, sources, &probed, named)
}

/// A volume batch's split, plus what the probe learned of each source still
/// there, which the walk takes as its top-level answer
/// (`delete_volume_files_with_progress_probed`).
pub(super) struct VolumeGoneSplit {
    pub split: GoneSplit,
    pub probed: HashMap<AppPathBuf, Listed>,
}

/// [`split_local`] for a batch on a `Volume`.
///
/// ❗ It asks the walk's own top-level question (`top_level_entry`: link-aware,
/// one request), and the walk reuses the answer. A second probe per item cost
/// an object store a HEAD (a folder, a listing too) its estimate never counts.
pub(super) async fn split_on(
    state: &WriteOperationState,
    volume: &dyn Volume,
    events: &dyn OperationEventSink,
    operation_id: &str,
    sources: &[AppPathBuf],
) -> VolumeGoneSplit {
    let mut answers = Vec::with_capacity(sources.len());
    let mut probed = HashMap::new();
    for source in sources {
        match top_level_entry(volume, source).await {
            Ok(listed) => {
                probed.insert(source.clone(), listed);
                answers.push(Probed::Kept);
            }
            Err(VolumeError::NotFound(_)) if is_listed_on(state, volume, source).await => {
                answers.push(Probed::Unreached);
            }
            Err(VolumeError::NotFound(_)) => answers.push(Probed::Gone),
            Err(_) => answers.push(Probed::Kept),
        }
    }
    let named = |source: &AppPathBuf| GoneName {
        shown: failed_path_text(source),
        name: label_of(source).unwrap_or_else(|| failed_path_text(source)),
    };
    VolumeGoneSplit {
        split: finish_split(state, events, operation_id, sources, &answers, named),
        probed,
    }
}

/// [`is_listed`] for a source on `volume`, off the runtime's workers. Only a volume over a local
/// path can list what no lookup finds.
async fn is_listed_on(state: &WriteOperationState, volume: &dyn Volume, source: &AppPathBuf) -> bool {
    if volume.local_path().is_none() || source.wire().is_ascii() {
        return false;
    }
    let Ok(native) = crate::wire_paths::start_native_on(volume, source) else {
        return false;
    };
    let runtime = state.scope().host().runtime();
    runtime
        .spawn_blocking(move || is_listed(&native))
        .await
        .unwrap_or(false)
}

/// How a gone source reads: its whole path, as the item event carries it, and its
/// name, as the completion's note shows it.
struct GoneName {
    shown: String,
    name: String,
}

fn finish_split<P: LogText>(
    state: &WriteOperationState,
    events: &dyn OperationEventSink,
    operation_id: &str,
    sources: &[P],
    probed: &[Probed],
    named: impl Fn(&P) -> GoneName,
) -> GoneSplit {
    let at = |answer: Probed| (0..sources.len()).filter(move |position| probed[*position] == answer);
    let kept: Vec<usize> = at(Probed::Kept).collect();
    for source in at(Probed::Unreached).map(|position| &sources[position]) {
        let source_path = named(source).shown;
        state.note_unreached(source_path.clone(), 1);
        events.emit_source_item_done(WriteSourceItemDoneEvent {
            operation_id: operation_id.to_string(),
            source_path,
            source_removed: false,
            outcome: SourceItemOutcome::Skipped,
            skip_reason: None,
        });
    }
    let gone_sources: Vec<&P> = at(Probed::Gone).map(|position| &sources[position]).collect();
    if gone_sources.is_empty() {
        return GoneSplit {
            kept,
            already_gone: None,
        };
    }
    for source in &gone_sources {
        // Info, not warn: an expected outcome, and warn reaches error-report bundles.
        log::info!(
            target: "already_gone",
            "op={operation_id}: {} was already gone; counting it as done",
            LogPrivate::path(*source)
        );
        events.emit_source_item_done(WriteSourceItemDoneEvent {
            operation_id: operation_id.to_string(),
            source_path: named(source).shown,
            source_removed: true,
            // Skipped, not Done: this operation removed nothing, and a moved-away
            // file still exists somewhere. A per-source consumer (an approved
            // suggestion's status) must not record it as deleted.
            outcome: SourceItemOutcome::Skipped,
            skip_reason: None,
        });
    }
    let name = match gone_sources.as_slice() {
        [only] => Some(named(only).name),
        _ => None,
    };
    GoneSplit {
        kept,
        already_gone: Some(AlreadyGone {
            item_count: gone_sources.len(),
            total_count: sources.len(),
            name,
        }),
    }
}

fn display_name(path: &Path) -> String {
    path.file_name().map_or_else(
        || crate::wire_paths::engine_text(path),
        |name| name.to_string_lossy().into_owned(),
    )
}

/// The terminal event for a batch with nothing left to do: every item was already gone, or is one
/// no path reaches.
pub(crate) fn complete_all_gone(
    state: &WriteOperationState,
    events: &dyn OperationEventSink,
    operation_id: &str,
    operation_type: WriteOperationType,
    already_gone: Option<AlreadyGone>,
) {
    let mut complete = WriteCompleteEvent::all_skipped(operation_id, operation_type, 0);
    complete.already_gone = already_gone;
    complete.out_of_reach = state.out_of_reach([]);
    events.emit_complete(complete);
}

/// A sink that stamps `already_gone` on the completion the walk emits, and
/// forwards everything else untouched (a [`SinkDecorator`]). The walkers stay
/// unaware of the pre-flight; the note rides the one terminal event the FE
/// already reads.
pub(crate) struct AlreadyGoneSink<'a> {
    inner: &'a dyn OperationEventSink,
    already_gone: Option<AlreadyGone>,
}

impl<'a> AlreadyGoneSink<'a> {
    pub(crate) fn new(inner: &'a dyn OperationEventSink, already_gone: Option<AlreadyGone>) -> Self {
        Self { inner, already_gone }
    }
}

impl SinkDecorator for AlreadyGoneSink<'_> {
    fn inner(&self) -> &dyn OperationEventSink {
        self.inner
    }
    fn emit_complete(&self, mut event: WriteCompleteEvent) {
        if event.already_gone.is_none() {
            event.already_gone.clone_from(&self.already_gone);
        }
        self.inner.emit_complete(event);
    }
}
