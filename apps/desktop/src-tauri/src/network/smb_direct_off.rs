//! What a person switched off, and closing the direct connections it covers.
//!
//! Two switches keep Cmdr's own connection off a share: "Connect directly to SMB shares",
//! for every share, and the share's own "Use Cmdr's fast direct connection".
//! [`switched_off`] reads both. A flip closes what's open right away, a session a running
//! copy still holds after a newer one took its place included, and the registry knows only
//! the newest, so [`note_session`] keeps the off switch of every session the app opens.
//!
//! What a flip does around the closing, and what serves the share next:
//! `smb_direct_switch.rs`.

use std::collections::BTreeSet;
use std::sync::{LazyLock, Mutex};

use cmdr_fs::volume::OffSwitch;
use serde::{Deserialize, Serialize};

use crate::ignore_poison::IgnorePoison;

/// Which switch keeps the direct connection off a share.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum DirectOffScope {
    /// "Connect directly to SMB shares" is off. ❗ Says nothing about the share's own switch,
    /// which may be off as well.
    EveryShare,
    /// Only this share's own switch is off.
    ThisShare,
}

/// Which switch, if any, keeps the direct connection off `share`. `servers` takes every
/// spelling the caller has, as `known_shares::direct_connection_enabled` does.
pub(crate) fn switched_off(servers: &[&str], share: &str) -> Option<DirectOffScope> {
    if !crate::network::smb_switches::is_direct_smb_enabled() {
        Some(DirectOffScope::EveryShare)
    } else if !crate::network::known_shares::direct_connection_enabled(servers, share) {
        Some(DirectOffScope::ThisShare)
    } else {
        None
    }
}

/// Who a direct connection is for, which decides what a switch that's off means for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AskedBy {
    /// Nobody clicked for it (a mount, the indexer, an agent): either switch keeps it away.
    Cmdr,
    /// A person clicked "Connect directly", which goes past a switch that was off at the
    /// click. ❗ Not past one flipped off since: the click waits for a name, a password, and
    /// the dial, and what they switched off meanwhile is the newer choice.
    Person {
        /// "Connect directly to SMB shares" at the click. The share's own switch needs no
        /// note, since the click turns it on.
        setting_was_on: bool,
    },
}

impl AskedBy {
    /// A person's click, now. ❗ Once the click has turned the share's own switch on.
    pub(crate) fn person() -> Self {
        Self::Person {
            setting_was_on: crate::network::smb_switches::is_direct_smb_enabled(),
        }
    }

    /// Which switch, if any, keeps this connection off `share`.
    pub(crate) fn refused(self, servers: &[&str], share: &str) -> Option<DirectOffScope> {
        match self {
            Self::Cmdr | Self::Person { setting_was_on: true } => switched_off(servers, share),
            Self::Person { setting_was_on: false } => {
                (!crate::network::known_shares::direct_connection_enabled(servers, share))
                    .then_some(DirectOffScope::ThisShare)
            }
        }
    }
}

/// A session the app opened, for as long as anyone holds it.
#[derive(Clone)]
struct OpenSession {
    volume_id: String,
    servers: Vec<String>,
    share: String,
    switch: OffSwitch,
}

static OPEN_SESSIONS: LazyLock<Mutex<Vec<OpenSession>>> = LazyLock::new(Mutex::default);

/// Keeps `switch` for the session just opened to `share`.
///
/// ❗ Before the session is registered, and before the caller's last [`switched_off`] read:
/// a flip stores the choice first and closes the sessions second, so a session is either
/// here to be closed or its dialer sees the switch off.
pub(crate) fn note_session(volume_id: &str, servers: &[&str], share: &str, switch: Option<OffSwitch>) {
    let Some(switch) = switch else {
        return;
    };
    let mut open = OPEN_SESSIONS.lock_ignore_poison();
    open.retain(|session| !session.switch.is_spent());
    open.push(OpenSession {
        volume_id: volume_id.to_string(),
        servers: servers.iter().map(|server| server.to_string()).collect(),
        share: share.to_string(),
        switch,
    });
}

/// The server and the share of a direct session that's open for `volume_id`, by the names it
/// was dialed for. For when the mount beside it, which would say, isn't answering.
pub(crate) fn share_of_open_session(volume_id: &str) -> Option<(String, String)> {
    let open = OPEN_SESSIONS.lock_ignore_poison();
    let session = open
        .iter()
        .rfind(|session| session.volume_id == volume_id && !session.switch.is_spent())?;
    Some((session.servers.first()?.clone(), session.share.clone()))
}

/// Closes every direct session there is now. ❗ Which those are is settled by the call, ❌ not
/// by the first poll: a person can click "Connect directly" right after the flip, and that
/// session is theirs to keep.
pub(crate) fn close_every_session() -> impl Future<Output = BTreeSet<String>> {
    close(|_| true)
}

/// Closes every direct session to a share whose own switch is off now.
///
/// ❗ Asks each session's share rather than one volume id: one share can be mounted under two
/// ids (by name and by address), and the switch is about the share.
pub(crate) fn close_sessions_of_switched_off_shares() -> impl Future<Output = BTreeSet<String>> {
    close(|session| {
        let servers: Vec<&str> = session.servers.iter().map(String::as_str).collect();
        !crate::network::known_shares::direct_connection_enabled(&servers, &session.share)
    })
}

/// All at once: the first poll of each cuts its session off, so one that's slow to hang up
/// holds up no other.
fn close<C: Fn(&OpenSession) -> bool>(covered: C) -> impl Future<Output = BTreeSet<String>> + use<C> {
    // Asked outside this lock: a share's switch is behind `known_shares`' own.
    let open = OPEN_SESSIONS.lock_ignore_poison().clone();
    let closing: Vec<_> = open
        .into_iter()
        .filter(|session| !session.switch.is_spent() && covered(session))
        .collect();
    async move {
        futures_util::future::join_all(closing.iter().map(|session| session.switch.switch_off())).await;
        closing.into_iter().map(|session| session.volume_id).collect()
    }
}
