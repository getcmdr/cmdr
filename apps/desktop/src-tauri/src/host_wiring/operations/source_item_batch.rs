//! Gathers one operation's per-item `source_item_done` events into a
//! [`WriteSourceItemsDoneEvent`] per short window, for `TauriEventSink` (#1968).
//!
//! The engine finishes top-level items as fast as the disk lets it: a same-disk
//! move of 200,000 files emits 200,000 of them in ~25 s, and each one crossing
//! to every webview on its own cost more there than the move cost here. The
//! engine still emits ONE event per item (`OperationEventSink` stays per item,
//! so a decorator or a test sees each); the sink adds each to a
//! [`SourceItemBatch`] and sends what [`SourceItemBatch::add`] and
//! [`SourceItemBatch::take`] hand back.
//!
//! The sink's half of the contract, each part load-bearing:
//! - **Arm a flush [`SourceItemBatch::WINDOW`] after a batch opens**
//!   ([`SourceItemAdded::arm_flush`]), and send whatever [`SourceItemBatch::take`] gives
//!   then: an item finished right before the operation parks on a person (a
//!   pause, a conflict prompt) must not wait for the next event to show.
//! - **Take and send the open batch BEFORE every other event of the operation**,
//!   so a consumer never sees an item after its operation's terminal event, and
//!   the progress it reads never runs ahead of the items behind it.

use std::sync::Mutex;
use std::time::Duration;

use cmdr_operations::{WriteSourceItemDoneEvent, WriteSourceItemsDoneEvent};

use crate::ignore_poison::IgnorePoison;

/// The items an operation finished that haven't been sent yet.
// DEFAULT-OK: an empty batch is the truthful start: nothing finished yet.
#[derive(Debug, Default)]
pub(crate) struct SourceItemBatch {
    open: Mutex<Option<WriteSourceItemsDoneEvent>>,
}

/// What the host does after [`SourceItemBatch::add`].
#[derive(Debug, PartialEq)]
#[must_use = "a batch it hands back is the host's to send, and an armed flush is the host's to schedule"]
pub(crate) struct SourceItemAdded {
    /// Send this now: a batch that filled up, or one of another operation that the
    /// new item closed.
    pub(crate) send_now: Option<WriteSourceItemsDoneEvent>,
    /// The item opened a batch: schedule a [`SourceItemBatch::take`] (and a send of
    /// what it gives) [`SourceItemBatch::WINDOW`] from now.
    pub(crate) arm_flush: bool,
}

impl SourceItemBatch {
    /// How long an item may wait for company: one display frame at 60 Hz, so a
    /// gradual deselection still moves every frame.
    pub(crate) const WINDOW: Duration = Duration::from_millis(16);
    /// The most items one batch carries, so a burst still crosses in pieces a
    /// webview handles inside a frame.
    pub(crate) const MAX_ITEMS: usize = 512;

    /// An empty batch.
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Adds `event` to the open batch.
    pub(crate) fn add(&self, event: WriteSourceItemDoneEvent) -> SourceItemAdded {
        let (operation_id, item) = event.into_batch_item();
        let mut open = self.open.lock_ignore_poison();
        match open.as_mut() {
            Some(batch) if batch.operation_id == operation_id => {
                batch.items.push(item);
                let full = batch.items.len() >= Self::MAX_ITEMS;
                SourceItemAdded {
                    send_now: full.then(|| open.take()).flatten(),
                    arm_flush: false,
                }
            }
            _ => {
                // A sink serves one operation, but an item of another closes the
                // open batch rather than joining it under the wrong id.
                let closed = open.replace(WriteSourceItemsDoneEvent {
                    operation_id,
                    items: vec![item],
                });
                SourceItemAdded {
                    send_now: closed,
                    arm_flush: true,
                }
            }
        }
    }

    /// The open batch, if any, to send now. Empty afterwards.
    pub(crate) fn take(&self) -> Option<WriteSourceItemsDoneEvent> {
        self.open.lock_ignore_poison().take()
    }
}

#[cfg(test)]
#[path = "source_item_batch_tests.rs"]
mod tests;
