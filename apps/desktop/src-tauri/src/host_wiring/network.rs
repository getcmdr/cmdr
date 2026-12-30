//! What `network` needs of the app, answered: the registry and the broadcasts, the volume host,
//! the frontend events, the secret store, the data folder, and what this run is. `network_host`
//! keeps it.

use std::path::PathBuf;
use std::sync::Arc;

use cmdr_fs::volume::VolumeId;
#[cfg(test)]
use cmdr_fs::volume::host::events::SecurityRefusal;
use cmdr_secrets::{SecretStore, SecretStoreError};
use tauri::AppHandle;

use crate::events::network_mapping::TauriNetworkEvents;
#[cfg(test)]
use crate::events::network_mapping::{record_direct_connection_refusal, record_share_listing_refusal};
use crate::volume_broadcast::{self, MovedPlace, RootChangeKind, ServerPlaceMoved, VolumeRootChanged};
use cmdr_network::events::NetworkEvents;
use cmdr_network::from_app::{FromApp, ThisRun};
use cmdr_network::live_volumes::{EditedRoot, LiveVolumes, MovedShare, VolumeNews};

/// Answers the network from this app. Once, in `setup()`, right after the volume host.
pub fn install(app: &AppHandle) {
    crate::network_host::install(wire(
        Arc::new(TauriNetworkEvents::new(app.clone())),
        crate::config::resolved_app_data_dir(app).ok(),
    ));
}

fn wire(events: Arc<dyn NetworkEvents>, data_dir: Option<PathBuf>) -> FromApp {
    FromApp {
        live: LiveVolumes {
            registry: crate::volume_registry::get_volume_manager(),
            news: Arc::new(AppVolumeNews),
        },
        host: crate::volume_host::host(),
        events,
        secrets: Arc::new(AppSecrets),
        data_dir,
        run: ThisRun {
            is_e2e: crate::test_mode::is_e2e_mode,
            update_explains_a_block: crate::after_update::update_explains_a_block,
            #[cfg(feature = "playwright-e2e")]
            stubbed_share_list_refusal: crate::test_mode::stubbed_ipc::stubbed_share_list_refusal,
        },
        favorites_follow: crate::favorites::store::follow_share_move,
    }
}

/// The app's broadcasts, and the open listings.
struct AppVolumeNews;

impl VolumeNews for AppVolumeNews {
    fn volumes_changed(&self) {
        volume_broadcast::emit_volumes_changed();
    }

    fn volume_gone(&self, volume_id: &VolumeId, volume_path: &str) {
        volume_broadcast::emit_volume_gone(volume_id, volume_path);
    }

    fn root_edited(&self, edited: EditedRoot) {
        volume_broadcast::emit_volume_root_changed(VolumeRootChanged {
            volume_id: edited.volume_id,
            old_root: edited.old_root,
            new_root: edited.new_root,
            old_landing: edited.old_landing,
            new_landing: edited.new_landing,
            kind: RootChangeKind::Edited,
        });
    }

    fn share_moved(&self, moved: MovedShare) {
        let ids = [(moved.old_volume_id.clone(), moved.new_volume_id.clone())];
        // Files, and the caller is on the runtime. Nothing here needs them moved first.
        tauri::async_runtime::spawn_blocking(move || crate::visits_host::follow_server_move(&ids));
        volume_broadcast::emit_server_place_moved(ServerPlaceMoved {
            old_prefix: moved.old_prefix,
            new_prefix: moved.new_mount_path.clone(),
            places: vec![MovedPlace {
                old_volume_id: moved.old_volume_id,
                new_volume_id: moved.new_volume_id,
                new_root: moved.new_mount_path.clone(),
                new_landing: moved.new_mount_path,
                name: moved.name,
                connection_state: Some(moved.connection_state),
            }],
        });
    }

    fn backend_replaced(&self, volume_id: &VolumeId) {
        crate::listing_host::listings().respell_on_volume(volume_id);
    }
}

/// The app's one secret store, asked for per call.
///
/// ❗ ❌ Never `crate::secrets::store()` at launch instead: the first read picks the store and
/// opens the system keyring, which belongs to the first password anyone needs.
pub(super) struct AppSecrets;

impl SecretStore for AppSecrets {
    fn set(&self, key: &str, value: &[u8]) -> Result<(), SecretStoreError> {
        crate::secrets::store().set(key, value)
    }

    fn get(&self, key: &str) -> Result<Vec<u8>, SecretStoreError> {
        crate::secrets::store().get(key)
    }

    fn delete(&self, key: &str) -> Result<(), SecretStoreError> {
        crate::secrets::store().delete(key)
    }

    fn keys(&self) -> Result<Vec<String>, SecretStoreError> {
        crate::secrets::store().keys()
    }
}

/// What a test binary's callers hand the network: the same answers, with no window to hear of
/// hosts, and a data folder that's never the developer's own (`config::standalone_app_data_dir`).
#[cfg(test)]
pub(crate) fn without_an_app() -> FromApp {
    wire(Arc::new(Unheard), crate::config::standalone_app_data_dir())
}

/// The frontend of a network with no app.
#[cfg(test)]
struct Unheard;

#[cfg(test)]
impl NetworkEvents for Unheard {
    fn host_found(&self, _host: cmdr_network::NetworkHost) {}
    fn host_resolved(&self, _host: cmdr_network::NetworkHost) {}
    fn host_lost(&self, _id: String) {}
    fn discovery_state_changed(&self, _state: cmdr_network::DiscoveryState) {}
    fn fell_back_to_os_mount(&self, _fallback: cmdr_network::events::OsMountFallback) {}
    fn os_mount_notice_withdrawn(&self, _volume_id: &VolumeId) {}
    fn share_listing_refused(&self, host_id: &str, refusal: SecurityRefusal) {
        record_share_listing_refusal(host_id, refusal);
    }
    fn direct_connection_refused(&self, volume_id: &VolumeId, refusal: SecurityRefusal) {
        record_direct_connection_refusal(volume_id, refusal);
    }
}
