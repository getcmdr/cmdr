//! What a move says while it compares the files a stopped move left in both places (`both_places.rs`).

use std::sync::{Arc, Mutex};

use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_operation_log::types::OperationId;

use crate::event_sinks::OperationEventSink;
use crate::rt::Instant;
use crate::state::WriteOperationState;
use crate::types::{WriteOperationPhase, WriteOperationType, WriteProgressEvent};

/// What a move says while it compares: its own stage, "Comparing the files in both places…", in bytes,
/// so a big file on a slow server moves the bar too.
pub(crate) struct ComparingProgress<'a> {
    events: &'a dyn OperationEventSink,
    state: &'a Arc<WriteOperationState>,
    operation_id: &'a OperationId,
    files_total: usize,
    bytes_total: u64,
    at: Mutex<At>,
}

/// How far it is.
struct At {
    files: usize,
    /// Of the files it's through with.
    bytes: u64,
    /// Of the one it's reading.
    in_hand: u64,
    size: u64,
    name: Option<String>,
    last_emit: Option<Instant>,
}

impl<'a> ComparingProgress<'a> {
    /// `files_total` and `bytes_total`: all there is to compare. Says nothing before the first file.
    pub(crate) fn new(
        events: &'a dyn OperationEventSink,
        state: &'a Arc<WriteOperationState>,
        operation_id: &'a OperationId,
        (files_total, bytes_total): (usize, u64),
    ) -> Self {
        Self {
            events,
            state,
            operation_id,
            files_total,
            bytes_total,
            at: Mutex::new(At {
                files: 0,
                bytes: 0,
                in_hand: 0,
                size: 0,
                name: None,
                last_emit: None,
            }),
        }
    }

    /// The comparison of a file called `name`, of `size` bytes, starts, from its first byte.
    pub(crate) fn begin(&self, name: Option<String>, size: u64) {
        let mut at = self.at.lock_ignore_poison();
        (at.name, at.size, at.in_hand) = (name, size, 0);
        self.emit(&mut at, false);
    }

    /// `run` more bytes of it are compared.
    pub(crate) fn compared(&self, run: u64) {
        let mut at = self.at.lock_ignore_poison();
        at.in_hand = (at.in_hand + run).min(at.size);
        self.emit(&mut at, false);
    }

    /// It's through with a file of `size` bytes, however much of it had to be read.
    pub(crate) fn end(&self, size: u64) {
        let mut at = self.at.lock_ignore_poison();
        at.files += 1;
        at.bytes += size;
        at.in_hand = 0;
        let is_last = at.files == self.files_total;
        self.emit(&mut at, is_last);
    }

    /// One tick, throttled unless it's the first or `must_send`.
    fn emit(&self, at: &mut At, must_send: bool) {
        let is_early = |last| crate::rt::since(last) < self.state.progress_interval;
        if !must_send && at.last_emit.is_some_and(is_early) {
            return;
        }
        at.last_emit = Some(crate::rt::now());
        let event = WriteProgressEvent::new(
            self.operation_id,
            WriteOperationType::Move,
            WriteOperationPhase::ComparingBoth,
            at.name.clone(),
            at.files,
            self.files_total,
            at.bytes + at.in_hand,
            self.bytes_total,
        );
        self.state.scope().status().update(
            self.operation_id,
            event.phase,
            event.current_file.clone(),
            event.files_done,
            event.files_total,
            event.bytes_done,
            event.bytes_total,
        );
        self.state.emit_progress_via_sink(self.events, event);
    }
}
