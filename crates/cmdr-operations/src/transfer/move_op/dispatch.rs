//! A local move's choice of engine, off its pre-flight's reads (`preflight.rs`):
//! every source on the destination's filesystem renames (`same_fs`), else the move
//! stages a copy (`cross_fs`).

use cmdr_fs::disk as fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use cmdr_fs::log_private::LogPrivate;

use super::preflight::MoveSource;
use super::{cross_fs, same_fs};
use crate::event_sinks::OperationEventSink;
use crate::scan_dry_run::handle_dry_run;
use crate::state::WriteOperationState;
use crate::types::{
    SourceItemOutcome, WriteOperationConfig, WriteOperationError, WriteOperationType, WriteSourceItemDoneEvent,
};
use crate::validation::{refuse_merging_what_might_be_itself, shares_filesystem};

/// A local move over `sources`, read here: the engine entry point tests drive. The
/// start runs [`super::preflight::gather`] itself, cancellable and reporting, and calls
/// [`move_gathered`].
#[cfg(test)]
pub(crate) fn move_files_with_progress_inner(
    events: &dyn OperationEventSink,
    operation_id: &str,
    state: &Arc<WriteOperationState>,
    sources: &[PathBuf],
    destination: &Path,
    config: &WriteOperationConfig,
) -> Result<(), WriteOperationError> {
    let gathered = super::preflight::gather(sources, destination, &config.leaves, None)?;
    move_gathered(
        crate::StartClock::new("move start"),
        events,
        operation_id,
        state,
        gathered,
        destination,
        config,
    )
}

/// A local move over the sources its pre-flight read (`preflight.rs`): what's
/// below asks the disk nothing per source that the pass already answered.
pub(crate) fn move_gathered(
    mut clock: crate::StartClock,
    events: &dyn OperationEventSink,
    operation_id: &str,
    state: &Arc<WriteOperationState>,
    gathered: Vec<MoveSource>,
    destination: &Path,
    config: &WriteOperationConfig,
) -> Result<(), WriteOperationError> {
    if config.dry_run {
        let sources: Vec<PathBuf> = gathered.into_iter().map(|source| source.entry.path).collect();
        handle_dry_run(
            true,
            &sources,
            destination,
            state,
            events,
            operation_id,
            WriteOperationType::Move,
            state.progress_interval,
            config.max_conflicts_to_show,
        )?;
        return Ok(());
    }

    // None of them may be replaced by another, one that's already in place included
    // (`picked_items.rs`).
    state
        .picked
        .start_local(gathered.iter().map(|source| &source.entry.path), || {
            state.intent().is_cancelled()
        });

    // An item asked to move into the folder it already lives in is already
    // where it was asked to go: nothing to write, and it reports itself done.
    // Identity is the file id (`lands_on_itself`), so a symlinked parent or a
    // case-differing path counts too. `transfer/DETAILS.md` § "Self-collision (duplicating in place)".
    //
    // Dropped HERE, above the same-FS / cross-FS split, so NEITHER engine can
    // see one: `move_with_rename` would hand a directory to
    // `merge_move_directory`, which threads the destination down through
    // recursion and would self-merge the tree; `move_with_staging` would land
    // its own staged copy over the original and then delete that original in
    // Phase 4.
    let (already_in_place, sources): (Vec<MoveSource>, Vec<MoveSource>) =
        gathered.into_iter().partition(|source| source.lands_on_itself);
    refuse_merging_what_might_be_itself(
        sources
            .iter()
            .filter(|source| source.entry.is_real_directory())
            .map(|source| source.entry.path.as_path()),
        destination,
        &config.leaves,
    )?;
    for source in &already_in_place {
        let source = &source.entry.path;
        log::info!(
            "move: {} is already in the destination, nothing to do",
            LogPrivate::path(source)
        );
        events.emit_source_item_done(WriteSourceItemDoneEvent {
            operation_id: operation_id.to_string(),
            source_path: crate::wire_paths::engine_text(source),
            // Nothing moved, so the source is exactly where it always was.
            source_removed: false,
            outcome: SourceItemOutcome::Done,
            skip_reason: None,
        });
    }
    let already_in_place = already_in_place.len();

    // Every source on the destination's filesystem renames; the destination is read
    // once, each source's device comes off its pre-flight read.
    let destination_meta = fs::metadata(destination).ok();
    let same_fs = destination_meta.as_ref().is_some_and(|destination_meta| {
        sources
            .iter()
            .all(|source| shares_filesystem(&source.entry, destination_meta, destination))
    });
    #[cfg(test)]
    let same_fs = same_fs
        && !sources
            .iter()
            .any(|source| state.scope().host().is_on_another_disk(&source.entry.path));
    clock.lap("folders that might merge into themselves, and the same-filesystem check");

    if same_fs {
        same_fs::move_with_rename(
            clock,
            events,
            operation_id,
            state,
            &sources,
            destination,
            config,
            already_in_place,
        )
    } else {
        let sources: Vec<PathBuf> = sources.into_iter().map(|source| source.entry.path).collect();
        cross_fs::move_with_staging(
            events,
            operation_id,
            state,
            &sources,
            destination,
            config,
            already_in_place,
        )
    }
}
