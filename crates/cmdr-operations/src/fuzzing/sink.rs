//! The sink every step's operation emits into ([`StepSink`]), and the
//! [`EventLog`] a replay compares: it records what a replay compares,
//! answers every prompt inline, and counts settles and terminal events, so
//! clause 9 can tell an operation that ended once from one that didn't.

use std::sync::{Arc, Mutex};

use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_operation_log::types::OperationId;
use serde::Serialize;
use serde_json::Value;
use tokio::sync::watch;

use super::judge::Terminal;
use super::program::Step;
use crate::Operations;
use crate::conflict_slot::ArmedConflict;
use crate::host::OperationEventSink;
use crate::transfer::volume::messages::SETTLED_TWICE;
use crate::types::{
    ConflictInfo, ConflictResolution, DryRunResult, LockedSourcesAnswer, ScanProgressEvent, SourcesGoneNext,
    WriteCancelledEvent, WriteCompleteEvent, WriteConflictResolvedEvent, WriteErrorEvent, WriteLockedSourcesEvent,
    WriteProgressEvent, WriteSettledEvent, WriteSourceItemDoneEvent, WriteSourcesGoneEvent,
};

/// Every event a step's operation emitted that a replay compares, as JSON
/// with its timing-only fields left out, in order.
// DEFAULT-OK: an empty log is the truth before the first event.
#[derive(Default)]
pub(crate) struct EventLog {
    pub(crate) events: Mutex<Vec<String>>,
}

impl EventLog {
    pub(crate) fn record(&self, name: &str, payload: &impl Serialize) {
        let payload = without_timing(serde_json::to_value(payload).expect("event payloads serialize"));
        self.events.lock_ignore_poison().push(format!("{name} {payload}"));
    }
}

/// `value` without the keys whose value is a moment, a span, or a rate: those
/// read the real clock, so they differ between two runs that did the same.
fn without_timing(value: Value) -> Value {
    match value {
        Value::Object(map) => Value::Object(
            map.into_iter()
                .filter(|(key, _)| !is_timing_key(key))
                .map(|(key, value)| (key, without_timing(value)))
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.into_iter().map(without_timing).collect()),
        other => other,
    }
}

fn is_timing_key(key: &str) -> bool {
    let lower = key.to_ascii_lowercase();
    ["At", "Ms", "Secs", "Seconds"]
        .iter()
        .any(|suffix| key.ends_with(suffix))
        || ["persecond", "eta", "elapsed", "duration", "bottleneck"]
            .iter()
            // allowed-error-string-match: matches JSON key NAMES in a transcript, not an error or state value.
            .any(|word| lower.contains(word))
}

/// The sink each step's operation emits into: it records what a replay
/// compares, answers every prompt inline (a task that waited for the clock
/// would deadlock a prompt parked on a blocking thread), and counts settles.
pub(crate) struct StepSink {
    /// Weak: an operation's state (and a retained failure) holds its sink, and
    /// a strong engine here would make that a cycle no input ever frees.
    engine: std::sync::Weak<crate::Inner>,
    answer: ConflictResolution,
    apply_to_all: bool,
    log: Arc<EventLog>,
    pub(crate) settles: watch::Sender<usize>,
    /// Every terminal event, in order, each with how many settles came before it.
    terminals: Mutex<Vec<(Terminal, usize)>>,
}

impl StepSink {
    pub(crate) fn new(engine: &Operations, step: &Step, log: Arc<EventLog>) -> Self {
        Self::answering(engine, step.answer, step.apply_to_all, log)
    }

    /// A sink that answers every clash prompt with `answer`, for all of them or one by one.
    pub(crate) fn answering(
        engine: &Operations,
        answer: ConflictResolution,
        apply_to_all: bool,
        log: Arc<EventLog>,
    ) -> Self {
        Self {
            engine: Arc::downgrade(&engine.inner),
            answer,
            apply_to_all,
            log,
            settles: watch::Sender::new(0),
            terminals: Mutex::default(),
        }
    }

    pub(crate) fn settles(&self) -> usize {
        *self.settles.borrow()
    }

    /// The terminal event the operation emitted before it settled: one that
    /// came after the settle breaks the contract (`write-settled` fires AFTER
    /// the terminal event), so the oracle reads that operation as silent.
    pub(crate) fn terminal(&self) -> Option<Terminal> {
        self.terminals
            .lock_ignore_poison()
            .first()
            .filter(|(_, settles_before)| *settles_before == 0)
            .map(|(terminal, _)| terminal.clone())
    }

    fn record_terminal(&self, terminal: Terminal) {
        self.terminals.lock_ignore_poison().push((terminal, self.settles()));
    }

    /// Clause 9's settled-twice arm: one settle at most, after one terminal
    /// event at most (a second terminal event ends the operation twice).
    pub(crate) fn assert_settled_at_most_once(&self) {
        assert!(self.settles() <= 1, "{SETTLED_TWICE}");
        let terminals = self.terminals.lock_ignore_poison().len();
        assert!(
            terminals <= 1,
            "{SETTLED_TWICE}: it emitted {terminals} terminal events"
        );
    }

    /// The engine, while the run still holds it.
    fn engine(&self) -> Option<Operations> {
        self.engine.upgrade().map(|inner| Operations { inner })
    }
}

impl OperationEventSink for StepSink {
    fn emit_progress(&self, event: WriteProgressEvent) {
        self.log.record("write-progress", &event);
    }
    fn emit_complete(&self, event: WriteCompleteEvent) {
        self.log.record("write-complete", &event);
        self.record_terminal(Terminal::Complete(Box::new(event)));
    }
    fn emit_cancelled(&self, event: WriteCancelledEvent) {
        self.log.record("write-cancelled", &event);
        self.record_terminal(Terminal::Cancelled(event));
    }
    fn emit_error(&self, event: WriteErrorEvent) {
        self.log.record("write-error", &event);
        self.record_terminal(Terminal::Failed(event));
    }
    fn emit_conflict(&self, event: ArmedConflict) {
        let event = event.into_event();
        self.log.record("write-conflict", &event);
        if let Some(engine) = self.engine() {
            let _ = engine.resolve_write_conflict(
                &OperationId::from_wire(event.operation_id),
                event.conflict_id,
                self.answer,
                self.apply_to_all,
            );
        }
    }
    fn emit_conflict_resolved(&self, _event: WriteConflictResolvedEvent) {}
    fn emit_source_item_done(&self, _event: WriteSourceItemDoneEvent) {}
    fn emit_sources_gone(&self, event: WriteSourcesGoneEvent) {
        self.log.record("write-sources-gone", &event);
        if let (SourcesGoneNext::AwaitingAnswer, Some(engine)) = (&event.next, self.engine()) {
            let _ = engine.continue_without_gone_sources(&OperationId::from_wire(event.operation_id));
        }
    }
    fn emit_locked_sources(&self, event: WriteLockedSourcesEvent) {
        self.log.record("write-locked-sources", &event);
        if let Some(engine) = self.engine() {
            let _ = engine.answer_locked_sources(
                &OperationId::from_wire(event.operation_id),
                LockedSourcesAnswer::MoveAnyway,
            );
        }
    }
    fn emit_scan_progress(&self, _event: ScanProgressEvent) {}
    fn emit_scan_conflict(&self, _conflict: ConflictInfo) {}
    fn emit_dry_run_complete(&self, _result: DryRunResult) {}
    fn emit_settled(&self, event: WriteSettledEvent) {
        self.log.record("write-settled", &event);
        self.settles.send_modify(|count| *count += 1);
    }
}
