//! Handing rows to the writer without ever waiting for room, for the journal's flush timer
//! (`capture/open_ops.rs`), which holds the lock every operation records under.

use std::sync::mpsc::TrySendError;

use super::{JournalItem, OperationLogWriter, WriteMessage};
use crate::types::OperationId;

impl OperationLogWriter {
    /// Queue `items` as one batch if the writer has room for it right now, and answer whether it
    /// did. Without room (or once the writer is gone) `items` keeps every row, in order.
    pub(crate) fn offer_items(&self, op_id: &OperationId, items: &mut Vec<JournalItem>) -> bool {
        let batch = WriteMessage::RecordItems {
            op_id: op_id.to_string(),
            items: std::mem::take(items),
        };
        match self.sender.try_send(batch) {
            Ok(()) => true,
            Err(TrySendError::Full(refused) | TrySendError::Disconnected(refused)) => {
                if let WriteMessage::RecordItems { items: back, .. } = refused {
                    *items = back;
                }
                false
            }
        }
    }
}

/// The receiving end of a writer that commits nothing: a test reads what was queued, in order,
/// and decides when the writer catches up.
#[cfg(test)]
pub(crate) mod held {
    use std::path::Path;
    use std::sync::{Arc, Mutex, mpsc};

    use super::super::{CHANNEL_CAPACITY, JournalItem, OperationLogWriter, WriteMessage};
    use crate::store::OperationLogStoreError;

    pub(crate) struct HeldWriter {
        queued: mpsc::Receiver<WriteMessage>,
    }

    /// What a test tells apart in the queue.
    pub(crate) enum Queued {
        /// A batch of rows.
        Rows(Vec<JournalItem>),
        /// Rows to commit before their items are written; the sender answers whether they are.
        Intended(Vec<JournalItem>, mpsc::Sender<Result<(), OperationLogStoreError>>),
        /// Somebody waits until everything queued before this is written; dropping the sender
        /// tells them it is.
        CaughtUp(mpsc::Sender<()>),
        /// The operation's end; dropping it answers the finalize as a gone writer would.
        End,
        Other,
    }

    impl HeldWriter {
        pub(crate) fn new() -> (OperationLogWriter, Self) {
            let (sender, queued) = mpsc::sync_channel(CHANNEL_CAPACITY);
            let writer = OperationLogWriter {
                sender,
                thread_handle: Arc::new(Mutex::new(None)),
                db_path: Path::new("/held/operation-log.db").to_path_buf(),
            };
            (writer, Self { queued })
        }

        /// The next message, waiting for it; `None` once nobody can send one any more.
        pub(crate) fn next(&self) -> Option<Queued> {
            self.queued.recv().ok().map(sort)
        }

        /// The next message if one is queued already.
        pub(crate) fn already_queued(&self) -> Option<Queued> {
            self.queued.try_recv().ok().map(sort)
        }
    }

    fn sort(message: WriteMessage) -> Queued {
        match message {
            WriteMessage::RecordItems { items, .. } => Queued::Rows(items),
            WriteMessage::IntendItems { items, reply, .. } => Queued::Intended(items, reply),
            WriteMessage::Flush(done) => Queued::CaughtUp(done),
            WriteMessage::FinalizeOperation { .. } => Queued::End,
            _ => Queued::Other,
        }
    }
}
