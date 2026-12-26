//! The `SettledOps` seam: how recently finished operations ended, and a signal that fires when
//! one settles or parks.
//!
//! The engine forgets an operation the moment it settles, so its ending survives only where the
//! host recorded it (the app's terminal ring, `crates/cmdr-ui-state/src/terminal_ops.rs`). The signal is what
//! lets `operation_status` wait without polling.

use cmdr_operation_log::types::OperationId;
use cmdr_operations::{SkippedItems, WriteOperationError, WriteOperationType};
use tokio::sync::watch;

/// The host's record of settled operations, and the change signal over it.
pub trait SettledOps: Send + Sync {
    /// How `operation_id` ended, while the host still remembers it. `None` for an operation
    /// that's still going, one never seen, or one old enough to have dropped off the record.
    fn settled(&self, operation_id: &OperationId) -> Option<SettledOp>;

    /// A receiver whose value changes each time any operation settles OR parks on a question
    /// (a name clash, sources gone, Locked items). Subscribe BEFORE reading state, then wait
    /// on `changed()`: a settle between the read and the wait still wakes it.
    fn subscribe(&self) -> watch::Receiver<u64>;
}

/// How one operation ended, as the host recorded it at its terminal event.
#[derive(Debug, Clone)]
pub struct SettledOp {
    /// What kind of operation it was.
    pub operation_type: WriteOperationType,
    /// Completed, cancelled, or failed.
    pub ending: SettledEnding,
    /// Files it did, ❌ never the skipped ones too, when its ending reports them: the number its history has.
    pub files_done: Option<u64>,
    /// Files it left out, whyever, when its ending reports them.
    pub files_skipped: Option<u64>,
    /// Bytes it wrote, when its ending reports them.
    pub bytes_done: Option<u64>,
    /// Why it stopped, for a failed one: the engine's typed reason.
    pub error: Option<WriteOperationError>,
    /// What it left out, and why (a protected entry, a link, a name already taken).
    pub skipped: SkipList,
}

/// Where a settled operation's skip list stands. It arrives with `write-settled`, after the
/// ending, so the host's record spends a moment [`Pending`](Self::Pending), and a read in that
/// moment must not answer "completed" as if nothing stayed behind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SkipList {
    /// The ending is recorded and `write-settled` hasn't followed yet: the operation isn't at rest.
    Pending,
    /// What it left out: `total: 0` means nothing, which is an answer too.
    Known(SkippedItems),
    /// This operation keeps no list (a delete, a rename, a tag).
    Unrecorded,
}

/// How an operation ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettledEnding {
    /// It finished.
    Completed,
    /// Someone stopped it, keeping what it had written.
    Cancelled,
    /// It couldn't finish.
    Failed,
}

impl SettledEnding {
    /// The word an agent reads.
    pub fn token(self) -> &'static str {
        match self {
            Self::Completed => "completed",
            Self::Cancelled => "cancelled",
            Self::Failed => "failed",
        }
    }
}
