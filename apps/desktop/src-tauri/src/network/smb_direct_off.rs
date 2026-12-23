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
    if !crate::file_system::is_direct_smb_enabled() {
        Some(DirectOffScope::EveryShare)
    } else if !crate::network::known_shares::direct_connection_enabled(servers, share) {
        Some(DirectOffScope::ThisShare)
    } else {
        None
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

/// Closes every direct session there is, and answers the volumes they served.
pub(crate) async fn close_every_session() -> BTreeSet<String> {
    close(|_| true).await
}

/// Closes every direct session to a share whose own switch is off now.
///
/// ❗ Asks each session's share rather than one volume id: one share can be mounted under two
/// ids (by name and by address), and the switch is about the share.
pub(crate) async fn close_sessions_of_switched_off_shares() -> BTreeSet<String> {
    close(|session| {
        let servers: Vec<&str> = session.servers.iter().map(String::as_str).collect();
        !crate::network::known_shares::direct_connection_enabled(&servers, &session.share)
    })
    .await
}

/// Closes every direct session opened for `volume_id`.
pub(crate) async fn close_sessions_of(volume_id: &str) {
    close(|session| session.volume_id == volume_id).await;
}

/// All at once: the first poll of each cuts its session off, so one that's slow to hang up
/// holds up no other.
async fn close(covered: impl Fn(&OpenSession) -> bool) -> BTreeSet<String> {
    // Asked outside this lock: a share's switch is behind `known_shares`' own.
    let open = OPEN_SESSIONS.lock_ignore_poison().clone();
    let closing: Vec<_> = open
        .into_iter()
        .filter(|session| !session.switch.is_spent() && covered(session))
        .collect();
    futures_util::future::join_all(closing.iter().map(|session| session.switch.switch_off())).await;
    closing.into_iter().map(|session| session.volume_id).collect()
}
