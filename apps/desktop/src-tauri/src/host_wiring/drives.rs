//! What the drives and the parts that follow the open listings need of the app, answered.
//! `drives_host` keeps what's built here.

use std::sync::Arc;

use cmdr_fs::app_path::AppPath;
use cmdr_fs::volume::host::VolumeHost;
use cmdr_fs::volume::{DirectoryChange, VolumeId};
use cmdr_index::host::volumes::ResolvedMtpObject;
use cmdr_listing::{ListingId, Listings};
use futures_util::FutureExt;
use futures_util::future::BoxFuture;
use tauri::AppHandle;

use crate::device_volumes::DeviceVolumeProvider;
use crate::drives_host::ListingParts;
use crate::events::drive_mapping::{self, AppDriveNews};
use cmdr_drives::drives::Drives;
use cmdr_drives::from_app::{DeviceEject, FromApp};
use cmdr_drives::git::wiring::GitBrowser;
use cmdr_drives::index_door::connect;
use cmdr_drives::index_provider::DriveProvider;
use cmdr_drives::listing_side::ListingSide;
use cmdr_drives::report::ErrorSite;
use cmdr_drives::restic::wiring::ResticBrowser;
use cmdr_drives::watcher::ListingWatches;

/// Connects the drives to this app. Once, in `setup()`, right after the network.
pub fn install(app: &AppHandle) {
    super::panes::install(app);
    crate::drives_host::install(wire(Some(app.clone())));
}

/// Builds the watches, the git browser, and the restic browser. Call once, before anything can ask
/// for a path: a route through a `.git` or a backup asks two of them.
pub fn install_listing_parts() {
    crate::drives_host::install_listing_parts(listing_parts());
}

pub(crate) fn listing_parts() -> ListingParts {
    let side: Arc<dyn ListingSide> = Arc::new(AppListingSide);
    ListingParts {
        watches: ListingWatches::new(Arc::clone(&side)),
        git: GitBrowser::new(Arc::clone(&side)),
        restic: ResticBrowser::new(side, crate::volume_registry::get_volume_manager),
    }
}

fn wire(app: Option<AppHandle>) -> Drives {
    connect(FromApp {
        network: crate::network_host::network().clone(),
        news: Arc::new(AppDriveNews::new(app)),
        index: crate::index_host::index,
        busy_volume_ids: || {
            crate::operations_host::operations()
                .map(cmdr_operations::Operations::busy_volume_ids)
                .unwrap_or_default()
        },
        device_of: |volume_id| {
            async move {
                let provider = crate::device_volumes::provider_for_volume_id(&volume_id).await?;
                Some(Arc::new(AppDevice(provider)) as Arc<dyn DeviceEject>)
            }
            .boxed()
        },
        row_sources: crate::volume_discovery::row_sources,
        list_locations: crate::volume_discovery::list_locations,
        git_portal: || Arc::clone(crate::drives_host::git().portal()),
        watches: crate::drives_host::watches().clone(),
        report_error,
    })
}

/// The drives a test binary's callers reach, since nothing installs there: the same answers, with no
/// window to tell.
#[cfg(test)]
pub(crate) fn without_an_app() -> Drives {
    wire(None)
}

/// What the index asks about mounted volumes, answered from this app.
pub(crate) fn index_provider() -> DriveProvider {
    DriveProvider {
        registry: crate::volume_registry::get_volume_manager,
        network: crate::network_host::network,
        resolve_mtp: |device_id, storage_id, handle| {
            Box::pin(async move {
                crate::mtp::connection_manager()
                    .resolve_object_for_index(&device_id, storage_id, handle)
                    .await
                    .map(|obj| ResolvedMtpObject {
                        path: obj.path,
                        is_directory: obj.is_directory,
                        size: obj.size,
                        modified_at: obj.modified_at,
                    })
                    .map_err(|e| format!("{e:?}").into())
            })
        },
    }
}

/// [`log_error!`](crate::log_error), for a line of the drives'.
fn report_error(site: ErrorSite, message: &str) {
    crate::logging::report_error(
        site.target,
        crate::logging::LogSite {
            module: site.module,
            line: site.line,
            signature: crate::logging::ErrorSignature::of_template(site.target, site.template),
        },
        message,
        crate::logging::CallStack::capture(),
    );
}

/// A device backend, for an eject.
struct AppDevice(Arc<dyn DeviceVolumeProvider>);

impl DeviceEject for AppDevice {
    fn id(&self) -> &'static str {
        self.0.id()
    }

    fn eject<'a>(&'a self, volume_id: &'a VolumeId) -> BoxFuture<'a, Result<(), String>> {
        self.0.eject(volume_id)
    }
}

/// The app's listings, for the parts that follow them.
struct AppListingSide;

impl ListingSide for AppListingSide {
    fn listings(&self) -> Listings {
        crate::listing_host::listings().clone()
    }

    fn host(&self) -> VolumeHost {
        crate::volume_host::host()
    }

    fn directory_changed(&self, volume_id: &VolumeId, parent: &AppPath, change: DirectoryChange) {
        crate::listing_host::directory_changed(volume_id, parent, change);
    }

    fn directory_deleted(&self, listing_id: &ListingId, path: &str) {
        if let Some(app) = super::panes::window() {
            drive_mapping::emit_directory_deleted(app, listing_id, path);
        }
    }

    fn before_arming(&self) {
        crate::test_mode::wait_for_listing_arm_release();
    }

    #[cfg(test)]
    fn stopped_watching(&self, listing_id: &ListingId) {
        crate::listing_host::tests::support::note_disarm(listing_id);
    }
}
