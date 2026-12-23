//! How the app closes a connection a person switched off, whoever is using it.
//!
//! The registry can't: a volume it replaced keeps serving the operations that already
//! hold it, and nothing leads from an id to that older instance any more. So the app
//! keeps an [`OffSwitch`] for every session it opens, and a switch flipped off closes
//! them all, the superseded ones included.
//!
//! ❗ Not an unmount and not a drop. The share may be fine and served another way a
//! moment later, but THIS session is over for good: everything on it fails with
//! [`VolumeError::DirectConnectionOff`](super::VolumeError::DirectConnectionOff), the
//! volume reads [`ConnectionState::SwitchedOff`](super::ConnectionState::SwitchedOff),
//! and no reconnect brings it back.

use std::future::Future;
use std::pin::Pin;
use std::sync::Weak;

/// State whose session a person can switch off. Implement it on whatever owns the
/// session, so every instance over that session goes with it.
pub trait SwitchesOff: Send + Sync {
    /// Closes the session for good. ❗ The first poll does what can't wait: from then
    /// on no call gets through and no reconnect starts. Idempotent.
    fn switch_off<'a>(&'a self) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>>;
}

/// The app's hold on one session, for switching it off. Keeps nothing alive.
#[derive(Clone)]
pub struct OffSwitch(Weak<dyn SwitchesOff>);

impl OffSwitch {
    /// A switch for the session `state` owns.
    pub fn new(state: Weak<dyn SwitchesOff>) -> Self {
        Self(state)
    }

    /// Closes the session, if anyone still holds it.
    pub async fn switch_off(&self) {
        if let Some(state) = self.0.upgrade() {
            state.switch_off().await;
        }
    }

    /// Whether the session's last holder let it go, so there's nothing left to close.
    pub fn is_spent(&self) -> bool {
        self.0.strong_count() == 0
    }
}
