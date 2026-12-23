//! How the check of an operation's sources ended it. A leaf of its own: both checks answer with
//! it, the binding's (`source_binding.rs`) and the queue's (`queued_sources.rs`), and the first
//! runs the second.

use super::types::WriteOperationError;

/// Why the check ended an operation before it did anything. ❗ Its terminal event is already
/// out (`write-complete` or `write-cancelled`), so the caller sends none; it only finalizes
/// the journal by [`Self::outcome`], ❌ never as done on sight: the history would then call a
/// cancelled operation done.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckEnded {
    /// Every source changed or left, so there's nothing to do.
    NothingLeft,
    /// It was cancelled.
    Cancelled,
}

impl CheckEnded {
    /// How the operation ended, in the shape every body returns: nothing left to do is done.
    pub(crate) fn outcome(self) -> Result<(), WriteOperationError> {
        match self {
            Self::NothingLeft => Ok(()),
            Self::Cancelled => Err(WriteOperationError::Cancelled {
                message: "Operation cancelled by user".into(),
            }),
        }
    }
}
