//! Keeping the Servers list (`smb://` on the `network` volume) current with no poll.
//!
//! Its rows are a fold over memory (`servers_listing.rs`), so a change to any input
//! (a host found, lost, or resolved, a `volumes-changed`, a share list's account) asks
//! for ONE re-list once the burst goes quiet, handed to the panes as a whole
//! (`DirectoryChange::Replaced`): the engine diffs it by path and patches.
//!
//! An open share list (`smb://<server>`) re-lists on the same requests, from the share
//! cache only, so its saved shares' dots, pins, and accounts follow the stores and the
//! mount table (`share_list_volume.rs::cached_share_list_entries`); ❌ never a dial.
//!
//! ❗ Nothing happens while no pane shows `smb://`: a request with no listing open costs
//! a lookup and schedules nothing, and a quiet burst checks again before it builds rows.
//! A discovery storm is one re-list per quiet window, ❌ never one per event.

use cmdr_volumes::VolumeManager;
use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::volume::host::VolumeHost;
use cmdr_fs::volume::{DirectoryChange, DirectoryRead, VolumeId};

use crate::share_list_path::NetworkPath;
use crate::share_list_volume::SmbServerVolume;

/// How long the inputs stay quiet before the list re-lists: a browse resolving a dozen
/// hosts, or a mount that changes the volume list twice, is one re-list.
pub(crate) const QUIET: Duration = Duration::from_millis(150);

/// The Servers list's listings, as the re-list sees them. The app's answer is
/// [`AppServersList`]; a test hands in its own.
pub trait ServersList: Send + Sync {
    /// Whether a pane shows the Servers list.
    fn is_shown(&self) -> bool;

    /// Builds the rows afresh and hands them to the panes showing them.
    fn relist(&self);
}

/// The debounce: each request bumps the generation, and only the request still newest
/// once [`QUIET`] has passed re-lists.
pub(crate) struct Relist {
    generation: AtomicU64,
    list: Arc<dyn ServersList>,
}

impl Relist {
    pub(crate) fn new(list: Arc<dyn ServersList>) -> Arc<Self> {
        Arc::new(Self {
            generation: AtomicU64::new(0),
            list,
        })
    }

    /// Asks for a re-list. `None` when no pane shows the list (nothing to spawn);
    /// otherwise the wait to spawn, which re-lists only if no newer request came in.
    pub(crate) fn request(self: &Arc<Self>) -> Option<impl Future<Output = ()> + Send + 'static> {
        if !self.list.is_shown() {
            return None;
        }
        let generation = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        let relist = Arc::clone(self);
        Some(async move {
            tokio::time::sleep(QUIET).await;
            if relist.generation.load(Ordering::SeqCst) == generation && relist.list.is_shown() {
                relist.list.relist();
            }
        })
    }
}

/// The Servers list on a registered volume: the app's `network`, or a test's own id.
pub struct AppServersList {
    /// The id the volume is registered under.
    pub volume_id: VolumeId,
    /// Where the volume is.
    pub volumes: &'static VolumeManager,
    /// What the panes show, and how they hear of a change.
    pub host: VolumeHost,
}

impl AppServersList {
    /// Every spelling of `smb://` and of a share list a listing on the volume is open at,
    /// as the listing host seam hands it back: what a change is reported under.
    fn shown_at(&self) -> Vec<AppPathBuf> {
        let mut paths: Vec<AppPathBuf> = self
            .host
            .listings()
            .open_listing_paths(&self.volume_id)
            .into_iter()
            .filter(|path| {
                matches!(
                    NetworkPath::of(&path.wire()),
                    NetworkPath::ServersList | NetworkPath::ShareList(_)
                )
            })
            .collect();
        paths.sort();
        paths.dedup();
        paths
    }
}

impl ServersList for AppServersList {
    fn is_shown(&self) -> bool {
        !self.shown_at().is_empty()
    }

    /// The Servers list re-lists from memory; a share list re-lists from the share cache
    /// with its saved shares' facts read afresh (a pin, a Forget share, a mount), and
    /// stays as it is when the cache holds nothing. ❌ Neither dials.
    fn relist(&self) {
        let Some(volume) = self.volumes.get(&self.volume_id) else {
            return;
        };
        let Some(servers) = volume.as_any().downcast_ref::<SmbServerVolume>() else {
            return;
        };
        let mut server_entries = None;
        for path in self.shown_at() {
            let text = path.wire();
            let entries = match NetworkPath::of(&text) {
                NetworkPath::ServersList => server_entries.get_or_insert_with(|| servers.server_entries()).clone(),
                _ => match servers.cached_share_list_entries(&text) {
                    Some(entries) => entries,
                    None => continue,
                },
            };
            // Read from memory just now, so it can't race a patch: dated on arrival.
            let change = DirectoryChange::Replaced {
                entries,
                read: DirectoryRead::undated(),
            };
            self.host.listings().directory_changed(&self.volume_id, &path, change);
        }
    }
}

/// The app's one debounce, over the `network` volume, and the host its waits run on.
/// Whoever learns of a changed input holds a clone.
#[derive(Clone)]
pub struct ServersRelist {
    relist: Arc<Relist>,
    host: VolumeHost,
}

impl ServersRelist {
    /// Over the `network` volume in `volumes`. ❗ One per app: two would each re-list.
    pub fn new(volumes: &'static VolumeManager, host: VolumeHost) -> Self {
        Self {
            relist: Relist::new(Arc::new(AppServersList {
                volume_id: cmdr_fs::volume::network_volume_id(),
                volumes,
                host: host.clone(),
            })),
            host,
        }
    }

    /// Asks the Servers list to re-list once its inputs go quiet. Any thread. What asks on
    /// every change of an input: `cmdr_lib::events::network_mapping::relist_servers_on_changes`.
    pub fn request(&self) {
        if let Some(wait) = self.relist.request() {
            self.host.runtime().spawn(wait);
        }
    }
}

#[cfg(test)]
#[path = "servers_relist_test.rs"]
mod tests;
