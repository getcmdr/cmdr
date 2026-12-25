//! What a move that copies first says while it removes the originals: its own stage, "Removing the
//! originals…", counting the items the person picked.
//!
//! All three such moves tick through here: between two local disks (`move_op/source_sweep.rs`),
//! between two volumes (`volume/held_sweeps.rs`), and into a zip (`../archive_edit/copy_into.rs`).
//! Without it the last thing a person sees is the copy's full bar, with the whole removal still
//! ahead. Why the bar counts picked items, and no bytes: `DETAILS.md` § "The source sweep reports
//! itself".

use std::sync::Arc;

use crate::event_sinks::OperationEventSink;
use crate::rt::Instant;
use crate::state::WriteOperationState;
use crate::types::{WriteOperationPhase, WriteOperationType, WriteProgressEvent};

pub(crate) struct OriginalsProgress<'a> {
    events: &'a dyn OperationEventSink,
    state: &'a Arc<WriteOperationState>,
    operation_id: &'a str,
    /// What the operation reports itself as: a move into a zip is an archive edit.
    operation_type: WriteOperationType,
    total: usize,
    last_tick: Instant,
}

impl<'a> OriginalsProgress<'a> {
    /// Opens the stage at `done` of `total`, unthrottled: this is what takes the dialog off the
    /// copy's full bar, and the first original can take minutes.
    pub(crate) fn open(
        events: &'a dyn OperationEventSink,
        state: &'a Arc<WriteOperationState>,
        (operation_id, operation_type): (&'a str, WriteOperationType),
        done: usize,
        total: usize,
    ) -> Self {
        let progress = Self {
            events,
            state,
            operation_id,
            operation_type,
            total,
            last_tick: crate::rt::now(),
        };
        progress.emit(None, done);
        progress
    }

    /// `done` originals are dealt with, the last of them called `name`. Throttled.
    pub(crate) fn tick(&mut self, done: usize, name: impl FnOnce() -> Option<String>) {
        if crate::rt::since(self.last_tick) >= self.state.progress_interval {
            self.emit(name(), done);
            self.last_tick = crate::rt::now();
        }
    }

    /// Closes the stage, unthrottled: a fast removal would otherwise leave the bar short of full.
    pub(crate) fn close(self, done: usize) {
        self.emit(None, done);
    }

    /// One tick, paired with its status-cache update, so nothing emits one without the other.
    fn emit(&self, current_file: Option<String>, done: usize) {
        self.state.emit_progress_via_sink(
            self.events,
            WriteProgressEvent::new(
                self.operation_id.to_string(),
                self.operation_type,
                WriteOperationPhase::Deleting,
                current_file.clone(),
                done,
                self.total,
                0,
                0,
            ),
        );
        self.state.scope().status().update(
            self.operation_id,
            WriteOperationPhase::Deleting,
            current_file,
            done,
            self.total,
            0,
            0,
        );
    }
}
