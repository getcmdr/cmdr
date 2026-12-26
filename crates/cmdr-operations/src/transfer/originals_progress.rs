//! What a move that copies first says while it removes the originals: its own stage, "Removing the
//! originals…", counting files.
//!
//! All three such moves tick through here: between two local disks (`move_op/source_sweep.rs`),
//! between two volumes (`volume/held_sweeps.rs`), and into a zip (`../archive_edit/copy_into.rs`).
//! Without it the last thing a person sees is the copy's full bar, with the whole removal still
//! ahead. Why the bar counts files, and no bytes: `DETAILS.md` § "The source sweep reports
//! itself".

use cmdr_operation_log::types::OperationId;
use std::cell::Cell;
use std::sync::{Arc, Mutex};

use cmdr_fs::ignore_poison::IgnorePoison;

use crate::event_sinks::OperationEventSink;
use crate::rt::Instant;
use crate::state::WriteOperationState;
use crate::types::{WriteOperationPhase, WriteOperationType, WriteProgressEvent};

pub(crate) struct OriginalsProgress<'a> {
    events: &'a dyn OperationEventSink,
    state: &'a Arc<WriteOperationState>,
    operation_id: &'a OperationId,
    /// What the operation reports itself as: a move into a zip is an archive edit.
    operation_type: WriteOperationType,
    total: usize,
    /// When the last tick was, and what it said. Behind a lock, so a sweep can tick from inside a folder.
    last_tick: Mutex<(Instant, usize)>,
}

impl<'a> OriginalsProgress<'a> {
    /// Opens the stage at `done` of `total`, unthrottled: this is what takes the dialog off the
    /// copy's full bar, and the first original can take minutes.
    pub(crate) fn open(
        events: &'a dyn OperationEventSink,
        state: &'a Arc<WriteOperationState>,
        (operation_id, operation_type): (&'a OperationId, WriteOperationType),
        done: usize,
        total: usize,
    ) -> Self {
        let progress = Self {
            events,
            state,
            operation_id,
            operation_type,
            total,
            last_tick: Mutex::new((crate::rt::now(), done)),
        };
        progress.emit(None, done);
        progress
    }

    /// `done` originals are dealt with, the last of them called `name`. Throttled, and silent when nothing new is.
    pub(crate) fn tick(&self, done: usize, name: impl FnOnce() -> Option<String>) {
        let mut last_tick = self.last_tick.lock_ignore_poison();
        let (at, said) = *last_tick;
        if done != said && crate::rt::since(at) >= self.state.progress_interval {
            self.emit(name(), done);
            *last_tick = (crate::rt::now(), done);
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
                self.operation_id,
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

/// The landed files a local sweep is through with, and those of them that are gone.
// DEFAULT-OK: zero is a sweep that hasn't looked at a file yet.
#[derive(Default)]
pub(crate) struct SweptFiles {
    pub(crate) dealt: Cell<usize>,
    pub(crate) gone: Cell<usize>,
}

impl SweptFiles {
    pub(crate) fn note(&self, went: bool) {
        self.dealt.set(self.dealt.get() + 1);
        self.gone.set(self.gone.get() + usize::from(went));
    }
}
