//! A collector that runs an app's side effects where its real sink does: at the terminal event, while the
//! engine still knows the operation.

use std::sync::Arc;

use crate::event_sinks::{CollectorEventSink, OperationEventSink};
use crate::host::SinkDecorator;
use crate::types::{WriteCancelledEvent, WriteCompleteEvent, WriteErrorEvent, WriteSourceItemDoneEvent};

/// What an app does with an event before its windows hear of it.
pub enum HeardEvent {
    /// One source is done.
    SourceItemDone(WriteSourceItemDoneEvent),
    /// It went through.
    Complete(Box<WriteCompleteEvent>),
    /// It was canceled.
    Cancelled(WriteCancelledEvent),
    /// It failed.
    Error(WriteErrorEvent),
}

/// Hands each [`HeardEvent`] to `effects`, then to `inner`.
pub struct WithEffects {
    /// What collects them all.
    pub inner: Arc<CollectorEventSink>,
    /// The app's side effects.
    pub effects: Box<dyn Fn(HeardEvent) + Send + Sync>,
}

impl SinkDecorator for WithEffects {
    fn inner(&self) -> &dyn OperationEventSink {
        &*self.inner
    }
    fn emit_source_item_done(&self, event: WriteSourceItemDoneEvent) {
        (self.effects)(HeardEvent::SourceItemDone(event.clone()));
        self.inner.emit_source_item_done(event);
    }
    fn emit_complete(&self, event: WriteCompleteEvent) {
        (self.effects)(HeardEvent::Complete(Box::new(event.clone())));
        self.inner.emit_complete(event);
    }
    fn emit_cancelled(&self, event: WriteCancelledEvent) {
        (self.effects)(HeardEvent::Cancelled(event.clone()));
        self.inner.emit_cancelled(event);
    }
    fn emit_error(&self, event: WriteErrorEvent) {
        (self.effects)(HeardEvent::Error(event.clone()));
        self.inner.emit_error(event);
    }
}
