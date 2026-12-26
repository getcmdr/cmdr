//! What the tools need of the servers and shares a person saved.

use cmdr_fs::volume::host::events::ConnectionNews;
use cmdr_nfs::NfsIdentity;
use cmdr_saved_servers::{SavedPlaceDial, SshHost};
use cmdr_suggested_ops::server::SavedServers;
use futures_util::future::{BoxFuture, FutureExt};
use tokio::sync::broadcast;

/// Saves a server by its address.
pub(crate) type AddServer = Box<dyn Fn(String) -> BoxFuture<'static, Result<AddedServer, String>> + Send + Sync>;

/// Forgets a server by its id.
pub(crate) type RemoveServer = Box<dyn Fn(&str) -> Result<(), String> + Send + Sync>;

/// The servers and shares a person saved, and connecting to them.
pub(crate) struct Servers {
    /// Saves a server by its address, once it answers, and tells every window.
    pub(crate) add: AddServer,
    /// Forgets a server added by hand, and tells every window.
    pub(crate) remove: RemoveServer,
    /// What the UI calls a server added by hand, `None` for an id nothing's saved under.
    pub(crate) label: Box<dyn Fn(&str) -> Option<String> + Send + Sync>,
    /// Everything saved, as a proposal is checked against it.
    pub(crate) saved: Box<dyn Fn() -> SavedServers + Send + Sync>,
    /// Every saved share.
    pub(crate) shares: fn() -> Vec<SavedShare>,
    /// When the saved share a volume id names was last connected, as stored.
    pub(crate) last_connected_at: fn(&str) -> Option<String>,
    /// Moves a share off its OS mount onto a direct connection, unless a person switched that off.
    pub(crate) connect_directly: fn(String) -> BoxFuture<'static, DirectConnection>,
    /// The names in the person's SSH config, resolved.
    pub(crate) ssh_hosts: fn() -> BoxFuture<'static, Vec<SshHost>>,
    /// Dials a saved place with what's stored for it.
    pub(crate) dial: fn(DialAsk) -> BoxFuture<'static, SavedPlaceDial>,
    /// Where a saved place opens when that isn't its root.
    pub(crate) landing: fn(&str) -> Option<String>,
    /// Every connection transition from now on.
    pub(crate) connection_news: fn() -> broadcast::Receiver<ConnectionNews>,
    /// Asks the window's reconnect manager to take a volume whose session dropped.
    pub(crate) ask_to_reconnect: Box<dyn Fn(&str) + Send + Sync>,
    /// Who this computer says it is to an NFS server.
    pub(crate) nfs_identity: fn() -> NfsIdentity,
}

/// A dial of one saved place.
pub(crate) struct DialAsk {
    pub(crate) volume_id: String,
    /// Names this attempt.
    pub(crate) attempt_id: String,
}

/// A server that was just saved.
pub(crate) struct AddedServer {
    pub(crate) id: String,
    pub(crate) name: String,
}

/// One saved share.
pub(crate) struct SavedShare {
    pub(crate) volume_id: String,
    pub(crate) share_name: String,
    pub(crate) last_connected_at: String,
}

/// What asking for a direct connection came to.
pub(crate) enum DirectConnection {
    /// The share uses one now, or already did.
    Direct,
    /// A person switched direct connections off, so nothing was dialed or it was closed again.
    SwitchedOff,
    /// Nothing saved gets in.
    NeedsCredentials {
        server: String,
        share: String,
        why: WhyCredentials,
    },
    /// The server couldn't be reached.
    Unreachable {
        server: String,
        /// The typed reason's name.
        reason: String,
    },
    /// Nothing is mounted under that id anymore.
    VolumeGone,
    /// The mount didn't answer in time, and nothing was dialed.
    MountNotResponding,
    /// Something is mounted there, but no SMB share.
    NotSmbMount,
}

/// Why nothing saved got in.
#[derive(Clone, Copy)]
pub(crate) enum WhyCredentials {
    /// Nothing was offered.
    NoneSaved,
    /// The server didn't take the password.
    Rejected,
    /// The account signed in, and the share isn't open to it.
    AccountNotPermitted,
}

impl Servers {
    /// Nothing saved, and nothing that could be.
    pub(super) fn unconnected() -> Self {
        fn no_news() -> broadcast::Receiver<ConnectionNews> {
            broadcast::channel(1).1
        }
        fn nothing_yet() -> String {
            "nothing keeps servers yet".to_string()
        }
        Self {
            add: Box::new(|_| async { Err(nothing_yet()) }.boxed()),
            remove: Box::new(|_| Err(nothing_yet())),
            label: Box::new(|_| None),
            saved: Box::new(SavedServers::default),
            shares: Vec::new,
            last_connected_at: |_| None,
            connect_directly: |_| async { DirectConnection::VolumeGone }.boxed(),
            ssh_hosts: || async { Vec::new() }.boxed(),
            dial: |ask| {
                async move {
                    Err(cmdr_saved_servers::SavedPlaceRefusal::NoSuchServer {
                        volume_id: ask.volume_id,
                    })
                }
                .boxed()
            },
            landing: |_| None,
            connection_news: no_news,
            ask_to_reconnect: Box::new(|_| ()),
            nfs_identity: NfsIdentity::of_this_process,
        }
    }
}
