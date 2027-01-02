//! [`VolumeError::transport_fault`]: the one answer to "did the link fail, or did
//! the other end say no?". The one OS set behind it is
//! [`OsErrorClass::is_transport`].
//!
//! Every layer that reacts to a dropped connection asks this, typed: the transfer
//! engine's per-file retry and outage wait, its settle of an unanswered create,
//! and the local engine's error mapping (`cmdr-operations`
//! `error_classification.rs`). ❌ Don't keep a second errno list or a second
//! "is this transport" match anywhere: two lists drift (they did: one knew
//! `ECONNRESET` and the other didn't).

use super::VolumeError;
use crate::os_error::OsErrorClass;

/// Which way the link failed. The noun the retry policy, the outage wait, and the
/// error UX key off, so each can say WHY it waited without re-deriving it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransportFault {
    /// A deadline passed with no answer: the connection is likely dead and the
    /// socket doesn't know it yet ([`VolumeError::ConnectionTimeout`]).
    Timeout,
    /// The server answered, and the answer ended before it was whole
    /// ([`VolumeError::AnswerCutOff`]). Asking again may bring the rest, and a few
    /// tries that don't say there's no rest to bring.
    CutOff,
    /// The session or device went away mid-operation
    /// ([`VolumeError::DeviceDisconnected`]).
    ConnectionLost,
    /// The device's session died and a reopen is already running
    /// ([`VolumeError::DeviceSessionReset`], MTP).
    SessionReset,
    /// A cached handle went stale and the backend has already refreshed it
    /// ([`VolumeError::StaleDestinationHandle`], MTP).
    StaleHandle,
    /// The server dropped a request the operation's pause left silent, and the
    /// backend waited the pause out ([`VolumeError::PauseOutlasted`]). The
    /// person's pause caused it, so a retry policy ❌ must not count it as a
    /// failed attempt.
    PauseOutlasted,
    /// A person switched the connection off while the call ran
    /// ([`VolumeError::DirectConnectionOff`]). Its outcome is unknown, like any
    /// cut-off call's, but ❌ nothing may run it again or wait for the
    /// connection: [`Self::may_pass`] says so.
    SwitchedOff,
    /// The OS reported a dropped link ([`OsErrorClass::is_transport`]), typically
    /// from an OS-mounted network share. Carries its class.
    OsTransport(OsErrorClass),
}

impl TransportFault {
    /// Whether the link may come back by itself, so running the call again or
    /// waiting for the connection makes sense. ❗ A policy that does either asks
    /// this, ❌ not only whether there was a fault.
    #[must_use]
    pub fn may_pass(self) -> bool {
        match self {
            Self::SwitchedOff => false,
            Self::Timeout
            | Self::CutOff
            | Self::ConnectionLost
            | Self::SessionReset
            | Self::StaleHandle
            | Self::PauseOutlasted
            | Self::OsTransport(_) => true,
        }
    }
}

impl VolumeError {
    /// Whether this is a transport fault that may pass by itself, which is what
    /// running the call again, waiting for the connection, or keeping a partial to
    /// carry on from all bet on ([`TransportFault::may_pass`]).
    #[must_use]
    pub fn is_a_fault_that_may_pass(&self) -> bool {
        self.transport_fault().is_some_and(TransportFault::may_pass)
    }

    /// The transport fault this error is, or `None` for a refusal, a fact about
    /// the data, or a person's decision.
    ///
    /// Matched exhaustively on purpose: a new variant must decide, never inherit
    /// an answer from a wildcard. Classification is by variant and OS error class, ❌ never
    /// by message text.
    #[must_use]
    pub fn transport_fault(&self) -> Option<TransportFault> {
        match self {
            Self::ConnectionTimeout(_) => Some(TransportFault::Timeout),
            Self::AnswerCutOff(_) => Some(TransportFault::CutOff),
            Self::DeviceDisconnected(_) => Some(TransportFault::ConnectionLost),
            Self::DeviceSessionReset(_) => Some(TransportFault::SessionReset),
            Self::StaleDestinationHandle(_) => Some(TransportFault::StaleHandle),
            Self::PauseOutlasted(_) => Some(TransportFault::PauseOutlasted),
            Self::DirectConnectionOff(_) => Some(TransportFault::SwitchedOff),
            Self::IoError {
                raw_os_error: Some(_), ..
            } => self
                .os_class()
                .filter(|class| class.is_transport())
                .map(TransportFault::OsTransport),

            // Below: a decision, a refusal, or a fact about the data. Asking again
            // gets the same answer.
            Self::Cancelled(_) // the person asked us to stop; ❌ never a fault
            | Self::NotConnected(_) // nothing is dialing it; only opening it connects
            // The volume's own connection is fine, so an outage wait would never
            // end and a retry can't tell when the other server's back.
            | Self::LinkTargetUnreachable(_)
            | Self::LinkNeedsConsent(_) // the answer changes only when a person allows it
            // A share list has no session to wait out: the pane's Retry asks again.
            | Self::ShareListRefused(_)
            | Self::NotFound(_)
            | Self::PermissionDenied { .. }
            | Self::AlreadyExists(_)
            | Self::NotSupported
            | Self::ReadOnly(_)
            | Self::StorageFull { .. }
            | Self::NoRoomOnThisComputer { .. } // full until someone frees some space
            | Self::IsADirectory(_)
            | Self::NotADirectory(_) // a file is in the way until someone moves it
            | Self::NestedArchive(_) // a limit of what Cmdr browses, not of the connection
            | Self::NestedArchiveTooLarge { .. } // the same bytes need the same room
            | Self::MissingArchivePart(_) // gone until someone puts the part back
            | Self::ArchiveDamaged(_) // the same bytes decode the same way
            | Self::ArchiveTooLarge(_) // the same archive meets the same limit
            | Self::DiskImage { .. } // the same image
            | Self::InvalidName(_) // the destination can't hold this name
            | Self::DeletePending(_)
            | Self::FileInUse(_) // another handle keeps it out until someone closes it
            | Self::ColdStorage(_) // archived until someone restores it
            | Self::SourceChanged(_) // a new version is there; copying it is the person's call
            | Self::SourceChangedCopyStays { .. } // and the name is taken by now
            | Self::NoContent(_) // a link or a special file has no bytes, however often asked
            | Self::HoldsUnlistedItems(_) // those keys stay until another tool removes them
            | Self::LinkActsOnTarget(_) // the same server acts through it next time too
            | Self::NoOverwriteGuard(_) // the same server promises no more next time
            | Self::AmbiguousName(_) // two stored names fit; asking again asks the same question
            | Self::DuplicateName(_) // two siblings share the name until someone renames one
            | Self::SignatureInvalid(_) // a refused reply, and a possible sign of tampering
            | Self::EncryptionRequired(_) // the same server can't encrypt until it or the setting changes
            | Self::NegotiationInvalid(_) // an unconfirmed negotiation, and a possible sign of tampering
            | Self::EncryptionUnavailable(_) // the share's own requirement, until its settings change
            // The bytes arrived and the device sat on them: a resend of the whole
            // file ends the same way (ERR-K5BBD).
            | Self::WriteNotConfirmed(_)
            // The same stream gets the same answer; only a measured length helps.
            | Self::LengthRequired(_)
            | Self::IoError { raw_os_error: None, .. } // nothing to classify on
            | Self::NeedsPassword { .. }
            | Self::FriendlyGit(_) => None,
        }
    }
}
