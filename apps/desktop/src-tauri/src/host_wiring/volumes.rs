//! This app, acting as the host every storage backend asks its questions of.
//!
//! The mirror of `cmdr_fs::volume::host`: that module declares everything a
//! backend needs from the application around it, and this is the one place that
//! answers. Each answer is a small adapter living next to the subsystem that can
//! actually give it; all this does is collect them, and hand the result to
//! `volume_host`, which everyone else asks.
//!
//! - listings — `listing::backends::AppListings`
//! - events — `events::volume_mapping::TauriVolumeEvents`, behind
//!   `volume_registry::ArrivalOnReconnect`
//! - credentials — `network::credential_store::KeychainCredentials`
//! - host keys — `network::sftp_host_keys::AppHostKeys`
//! - pinned certificates — `network::webdav_certificates::AppTrustedCertificates`
//! - indexing — `index::VolumeIndexNotifier`
//! - activity — `priority::host_policy::AppUserActivity`
//! - analytics — `analytics::volume_sink::SpooledVolumeAnalytics`
//! - settings — `file_system::backend_settings::AppBackendSettings`
//! - scratch — `file_system::archive_scratch::AppArchiveScratch`
//! - same place — `network::smb_same_share::AppSamePlace`
//! - runtime — the app's own tokio handle, so there's one thread pool
//! - state dir — `<app data dir>/backend-state/`, one subdirectory per backend

use cmdr_fs::volume::VolumeId;
use std::sync::Arc;

use tauri::AppHandle;

use cmdr_fs::volume::host::VolumeHost;
use cmdr_fs::volume::host::events::{VolumeConnection, VolumeEventSink};

use crate::volume_registry::ArrivalOnReconnect;

/// The directory each backend's durable private state goes under
/// (`VolumeHost::state_dir`).
const BACKEND_STATE_DIR: &str = "backend-state";

/// The frontend channel of a host with no app: nobody to tell.
struct SilentVolumeEvents;

impl VolumeEventSink for SilentVolumeEvents {
    fn connection_changed(&self, _volume_id: &VolumeId, _connection: VolumeConnection) {}
}

/// Wires every seam but the frontend event channel and the state directory,
/// the two answers that need a running app.
fn wire(events: Option<Arc<dyn VolumeEventSink>>, state_root: Option<&std::path::Path>) -> VolumeHost {
    let builder = VolumeHost::builder()
        .listings(Arc::new(super::listing::backends::AppListings))
        .credentials(Arc::new(crate::network::credential_store::KeychainCredentials::new(
            Arc::new(super::network::AppSecrets),
        )))
        .host_keys(Arc::new(crate::network::sftp_host_keys::AppHostKeys))
        .certificates(Arc::new(crate::network::webdav_certificates::AppTrustedCertificates))
        // Mapped rather than passed through: a backend crate must not depend on
        // the index, or `cargo check` on it would compile a quarter of the app.
        .indexing(Arc::new(super::index::VolumeIndexNotifier))
        .activity(Arc::new(crate::priority::host_policy::AppUserActivity))
        .analytics(Arc::new(crate::analytics::volume_sink::SpooledVolumeAnalytics))
        .settings(Arc::new(crate::file_system::backend_settings::AppBackendSettings))
        .scratch(Arc::new(crate::file_system::archive_scratch::AppArchiveScratch::new()))
        .same_place(Arc::new(crate::network::smb_same_share::AppSamePlace));
    // ❗ Only from `install`: a test binary's host keeps backend state in
    // memory, so no cell ever writes into the real data dir.
    let builder = match state_root {
        Some(root) => builder.state_root(root),
        None => builder,
    };
    match events {
        Some(events) => builder
            // The app's own runtime, so background work a backend starts shares
            // one thread pool with everything else. Backends need this because
            // their watchers run on OS threads with no reactor, where
            // `tokio::spawn` panics.
            .runtime(tauri::async_runtime::handle().inner().clone())
            .events(Arc::new(ArrivalOnReconnect::new(
                crate::volume_registry::get_volume_manager(),
                events,
            )))
            .build(),
        // No `runtime` either: without an app there's no pool to join, and the
        // seam builds its own shared fallback on first use. A reconnect still
        // announces its volume: an app-side backend cell's leftovers are swept
        // on it the way the app's are.
        None => builder
            .events(Arc::new(ArrivalOnReconnect::new(
                crate::volume_registry::get_volume_manager(),
                Arc::new(SilentVolumeEvents),
            )))
            .build(),
    }
}

/// Wire every seam a backend can ask about to this app: runtime, listings,
/// events, credentials, trusted host keys, index notifications, activity,
/// analytics, settings, nested-archive scratch, and the backend state directory.
///
/// Call once, in `setup()`, before anything constructs a volume. Nothing here can
/// fail: a seam that isn't installed answers with a no-op rather than an error,
/// so a late call costs pane updates, not a launch.
pub fn install(app: &AppHandle) {
    // The typed connection transition becomes a Tauri payload in
    // `events/volume_mapping.rs` and nowhere else, which is what keeps every
    // user-facing word app-side.
    let state_root = match crate::config::resolved_app_data_dir(app) {
        Ok(dir) => Some(dir.join(BACKEND_STATE_DIR)),
        Err(e) => {
            log::warn!(target: "volume", "no app data dir for backend state ({e}); backends keep it in memory");
            None
        }
    };
    let host = wire(
        Some(Arc::new(crate::events::volume_mapping::TauriVolumeEvents::new(
            app.clone(),
        ))),
        state_root.as_deref(),
    );

    crate::volume_host::install(host);
}

/// The host a test binary's backends get, since nothing installs there: the same
/// wiring minus the frontend event channel, the app's runtime, and the state
/// directory. The adapters are process-global and work without an app, which is
/// what lets an app-side backend test assert on the real listing cache.
#[cfg(test)]
pub(crate) fn without_an_app() -> VolumeHost {
    wire(None, None)
}
