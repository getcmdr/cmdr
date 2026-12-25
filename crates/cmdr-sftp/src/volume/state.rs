//! Where a volume's session stands: this backend's own states, and the rung the
//! session came up on.
//!
//! The reporting rules (transitions, never states; a retired volume stays
//! silent; a failing call loses only the session it ran on) belong to
//! `cmdr_fs::volume::ConnectionReporter`, which every connecting backend shares.

use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::volume::host::events::VolumeConnection;
use cmdr_fs::volume::{CellState, ReportedState, Retirement, Retires, SelfHandle, SignInShape};

use super::SftpVolumeInner;
use crate::auth::{AcceptedMethods, AuthRungUsed, SignInRefusal, shape_of_rung};

/// How this volume's session stands.
///
/// Stored in a `ConnectionCell` beside the session's generation, for lock-free
/// reads from any thread. Four values
/// rather than SMB's two, because the last two are states this backend RESTS in:
/// a rung that redials out of the secret store stops after one refusal, and a key
/// that no longer matches must not come back at all until a human has looked at
/// it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum ConnectionState {
    /// The session is up and serving.
    Connected = 0,
    /// The session is gone and something is expected to retry.
    Disconnected = 1,
    /// Only the user can move this forward: retrying costs an authentication
    /// attempt and buys nothing.
    NeedsCredentials = 2,
    /// The server's key isn't the one trusted for it. ❌ Never reported as
    /// `NeedsCredentials`: putting a password box in front of a possible
    /// man-in-the-middle is how a password gets typed into one.
    NeedsHostKeyApproval = 3,
}

impl CellState for ConnectionState {
    const LIVE: Self = Self::Connected;
    const LOST: Self = Self::Disconnected;

    fn to_byte(self) -> u8 {
        self as u8
    }

    fn from_byte(byte: u8) -> Self {
        match byte {
            0 => Self::Connected,
            2 => Self::NeedsCredentials,
            3 => Self::NeedsHostKeyApproval,
            _ => Self::Disconnected,
        }
    }
}

/// Widens the backend's own state into the enum every connecting backend reports
/// in.
///
/// ❌ Deliberately not the frontend's wire enum: `events::volume_mapping` owns
/// that translation for every backend, and producing it here would weld this
/// crate to the app.
impl ReportedState for ConnectionState {
    fn reported(self) -> VolumeConnection {
        match self {
            ConnectionState::Connected => VolumeConnection::Connected,
            ConnectionState::Disconnected => VolumeConnection::Disconnected,
            ConnectionState::NeedsCredentials => VolumeConnection::NeedsCredentials,
            ConnectionState::NeedsHostKeyApproval => VolumeConnection::NeedsHostKeyApproval,
        }
    }
}

/// The connection-scoped half carries the flag, which is what the reconnect loop
/// reaches back through.
impl Retires for SftpVolumeInner {
    fn retirement(&self) -> &Retirement {
        self.connection.retirement()
    }
}

impl SftpVolumeInner {
    /// This volume's own handle, for the background work that has to keep asking
    /// whether the registry still serves it.
    pub(super) fn self_handle(&self) -> SelfHandle<SftpVolumeInner> {
        SelfHandle::new(self.me.clone())
    }

    /// Which credential built the live session.
    pub(super) fn auth_rung(&self) -> AuthRungUsed {
        self.standing.lock_ignore_poison().rung
    }

    /// Records how a fresh session came up. Whatever an earlier dial was refused for
    /// is over.
    pub(super) fn signed_in(&self, rung: AuthRungUsed, accepts: AcceptedMethods) {
        *self.standing.lock_ignore_poison() = SignInStanding {
            rung,
            accepts,
            refused: None,
        };
    }

    /// Records why the last dial wasn't let in, which is what a sign-in asks about.
    pub(super) fn sign_in_refused(&self, refusal: SignInRefusal) {
        self.standing.lock_ignore_poison().refused = Some(refusal);
    }

    /// What a sign-in on this volume asks for, right now.
    pub(super) fn sign_in_shape(&self) -> SignInShape {
        let standing = *self.standing.lock_ignore_poison();
        match standing.refused {
            Some(refusal) => refusal.shape(),
            None => shape_of_rung(standing.rung, standing.accepts),
        }
    }
}

/// What the server and this account last made of each other.
///
/// ❗ The LAST dial's answer wins over the rung the session was built on: a session
/// the agent built says "nothing to ask" until a redial finds the agent empty, and from
/// then on that server needs a person who can be asked for something.
#[derive(Debug, Clone, Copy)]
pub(super) struct SignInStanding {
    /// Which rung built the LIVE session, which is what decides whether a dropped
    /// one may rebuild itself (`crate::auth::reconnect_policy`).
    pub(super) rung: AuthRungUsed,
    /// What the server said it takes when that session came up.
    pub(super) accepts: AcceptedMethods,
    /// Why a later dial wasn't let in, until one is.
    pub(super) refused: Option<SignInRefusal>,
}

#[cfg(test)]
#[path = "state_test.rs"]
mod state_test;
