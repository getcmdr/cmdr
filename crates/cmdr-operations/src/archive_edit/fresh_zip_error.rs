//! Why making a fresh zip stopped. A leaf, so what the producer calls (`fresh_sidecars.rs`) can
//! stop it without importing it back.

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum FreshZipError {
    Cancelled,
    Source {
        entry: String,
        message: String,
    },
    CountMismatch {
        entry: String,
        expected: u64,
        actual: u64,
    },
    /// Another file sits under the name now, not the one the plan saw.
    SourceReplaced {
        entry: String,
    },
    Zip(String),
    /// The sidecars' names put the archive past the limit Cmdr's reader has on names.
    TooBigToOpen {
        max: u64,
    },
    OutputClosed,
    SourceChannelClosed,
    WorkerStart(String),
    ProducerPanicked,
}
