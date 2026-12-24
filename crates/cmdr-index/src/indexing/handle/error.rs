//! What the index's public calls fail with.

use crate::indexing::events::Diagnostic;
use cmdr_fs::volume::VolumeId;

/// Why an index operation couldn't be done.
///
/// Every variant a caller can act on is its own shape carrying the data needed
/// to act; [`Internal`](IndexError::Internal) is the residue, and its payload is
/// a log-only [`Diagnostic`]. ❌ Never branch on that text:
/// if a cause needs handling, it gets a
/// variant.
#[derive(Debug, thiserror::Error)]
pub enum IndexError {
    /// No index is registered for this volume, so there's nothing to act on. The
    /// normal answer for a drive that was never enabled, was turned off, or has
    /// been ejected — not a failure in itself.
    #[error("no index registered for volume '{volume_id}'")]
    NotIndexed {
        /// The volume that isn't indexed.
        volume_id: VolumeId,
    },
    /// The index has no data directory, so nothing can be opened on disk. Means
    /// the host never handed the index its configuration.
    #[error("the index has no data directory configured")]
    NotConfigured,
    /// This volume's transport isn't compiled on this platform, so it can't be
    /// indexed here.
    #[error("volume '{volume_id}' has no indexing transport on this platform")]
    UnsupportedVolume {
        /// The volume that has nowhere to run.
        volume_id: VolumeId,
    },
    /// No drive index can serve this volume's backend at all (a server over SFTP
    /// or WebDAV), so nothing is built for it and no walk runs. The same refusal
    /// `start_volume` gives such a volume, so no caller can stand an index up for
    /// one by any door.
    #[error("volume '{volume_id}' has a backend no drive index can serve")]
    NotIndexable {
        /// The volume no drive index can serve.
        volume_id: VolumeId,
    },
    /// Something below the API failed. Log-only detail; classify by the variants
    /// above, never by this text.
    #[error("{0}")]
    Internal(Diagnostic),
}

impl From<String> for IndexError {
    /// The bridge for internals that still report a formatted diagnostic. Every
    /// one of these is a candidate for its own variant; nothing may match on the
    /// text in the meantime.
    fn from(diagnostic: String) -> Self {
        Self::Internal(Diagnostic::from(diagnostic))
    }
}

impl From<crate::indexing::host::config::DataDirUnset> for IndexError {
    fn from(_: crate::indexing::host::config::DataDirUnset) -> Self {
        Self::NotConfigured
    }
}
