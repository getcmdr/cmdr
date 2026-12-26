//! A network of a test's own: its data folder, its secret store, its registry, and a record of
//! what it told the app. Two tests that each hold one share none of these, and neither can reach
//! a real keychain or a real server list. What they do still share: `DETAILS.md` § "What the app
//! hands in".

use std::ops::Deref;
use std::sync::{Arc, Mutex};

use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::volume::VolumeId;
use cmdr_fs::volume::host::events::SecurityRefusal;
use cmdr_secrets::SecretStore;

use super::credential_store::KeychainCredentials;
use super::events::{NetworkEvents, OsMountFallback};
use super::from_app::{FromApp, ThisRun};
use super::live_volumes::{EditedRoot, LiveVolumes, MovedShare, VolumeNews};
use super::{DiscoveryState, NetworkHost};
use crate::test_support::TestDir;

/// What a test hands the network. Reads as the [`FromApp`] it holds. ❗ Keep it bound for the
/// whole test: dropping it deletes the folder its passwords are in.
pub(crate) struct OwnNetwork {
    app: FromApp,
    /// What the network said about volumes.
    pub news: Arc<RecordedNews>,
    /// What the network said about hosts and the kernel mount.
    pub events: Arc<RecordedEvents>,
    /// The folder the secret store and the lists are in, deleted with this.
    _dir: TestDir,
}

impl OwnNetwork {
    /// With an empty registry of its own.
    pub fn new() -> Self {
        // Leaked: background tasks take the registry for as long as the process runs.
        let registry = Box::leak(Box::new(crate::volume_registry::test_support::own_registry()));
        let news = Arc::new(RecordedNews::default());
        Self::over(
            LiveVolumes {
                registry,
                news: Arc::clone(&news) as Arc<dyn VolumeNews>,
            },
            news,
        )
    }

    /// With the app's registry and broadcasts, for a test whose subject is a pane, a running
    /// operation, or a command above the network, which all read those. ❗ Register volumes
    /// under an id no other test uses.
    pub fn beside_the_app() -> Self {
        Self::over(crate::network_host::network().live.clone(), Arc::default())
    }

    fn over(live: LiveVolumes, news: Arc<RecordedNews>) -> Self {
        let dir = TestDir::new("own-network");
        let secrets: Arc<dyn SecretStore> = Arc::new(cmdr_secrets::testing::file_store(dir.to_path_buf()));
        let events = Arc::new(RecordedEvents::default());
        let app = FromApp {
            live,
            host: crate::volume_host::host().with_credentials(Arc::new(KeychainCredentials::new(Arc::clone(&secrets)))),
            events: Arc::clone(&events) as Arc<dyn NetworkEvents>,
            secrets,
            data_dir: Some(dir.to_path_buf()),
            run: ThisRun {
                is_e2e: || false,
                update_explains_a_block: || false,
                #[cfg(feature = "playwright-e2e")]
                stubbed_share_list_refusal: || None,
            },
            favorites_follow: |_, _| {},
        };
        Self {
            app,
            news,
            events,
            _dir: dir,
        }
    }
}

impl Deref for OwnNetwork {
    type Target = FromApp;

    fn deref(&self) -> &FromApp {
        &self.app
    }
}

/// One thing the network said about its volumes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Said {
    VolumesChanged,
    VolumeGone { volume_id: String, volume_path: String },
    RootEdited(EditedRoot),
    ShareMoved(MovedShare),
    BackendReplaced(VolumeId),
}

/// Everything said, in order.
#[derive(Default)]
pub(crate) struct RecordedNews(Mutex<Vec<Said>>);

impl RecordedNews {
    pub fn said(&self) -> Vec<Said> {
        self.0.lock_ignore_poison().clone()
    }

    fn note(&self, said: Said) {
        self.0.lock_ignore_poison().push(said);
    }
}

impl VolumeNews for RecordedNews {
    fn volumes_changed(&self) {
        self.note(Said::VolumesChanged);
    }

    fn volume_gone(&self, volume_id: &str, volume_path: &str) {
        self.note(Said::VolumeGone {
            volume_id: volume_id.to_string(),
            volume_path: volume_path.to_string(),
        });
    }

    fn root_edited(&self, edited: EditedRoot) {
        self.note(Said::RootEdited(edited));
    }

    fn share_moved(&self, moved: MovedShare) {
        self.note(Said::ShareMoved(moved));
    }

    fn backend_replaced(&self, volume_id: &VolumeId) {
        self.note(Said::BackendReplaced(volume_id.clone()));
    }
}

/// One thing the network said about a host or a share.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Heard {
    /// By the host's id.
    HostFound(String),
    HostResolved,
    HostLost(String),
    DiscoveryChanged,
    FellBack(OsMountFallback),
    NoticeWithdrawn(String),
    /// The host's id, and what was refused.
    ListingRefused(String, SecurityRefusal),
    /// The volume's id, and what was refused.
    DirectConnectionRefused(String, SecurityRefusal),
}

/// Everything heard, in order.
#[derive(Default)]
pub(crate) struct RecordedEvents(Mutex<Vec<Heard>>);

impl RecordedEvents {
    pub fn heard(&self) -> Vec<Heard> {
        self.0.lock_ignore_poison().clone()
    }

    fn note(&self, heard: Heard) {
        self.0.lock_ignore_poison().push(heard);
    }
}

impl NetworkEvents for RecordedEvents {
    fn host_found(&self, host: NetworkHost) {
        self.note(Heard::HostFound(host.id));
    }

    fn host_resolved(&self, _host: NetworkHost) {
        self.note(Heard::HostResolved);
    }

    fn host_lost(&self, id: String) {
        self.note(Heard::HostLost(id));
    }

    fn discovery_state_changed(&self, _state: DiscoveryState) {
        self.note(Heard::DiscoveryChanged);
    }

    fn fell_back_to_os_mount(&self, fallback: OsMountFallback) {
        self.note(Heard::FellBack(fallback));
    }

    fn os_mount_notice_withdrawn(&self, volume_id: &str) {
        self.note(Heard::NoticeWithdrawn(volume_id.to_string()));
    }

    fn share_listing_refused(&self, host_id: &str, refusal: SecurityRefusal) {
        self.note(Heard::ListingRefused(host_id.to_string(), refusal));
    }

    fn direct_connection_refused(&self, volume_id: &str, refusal: SecurityRefusal) {
        self.note(Heard::DirectConnectionRefused(volume_id.to_string(), refusal));
    }
}
