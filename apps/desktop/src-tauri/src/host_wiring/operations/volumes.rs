//! The write engine's registry questions, answered by the app's volume
//! registry.
//!
//! Every answer reaches `get_volume_manager()` per call, ❌ never once at
//! construction: the registry is the one place volumes come and go, and a host
//! built before it would answer from nothing forever.

use std::sync::Arc;

use cmdr_fs::app_path::{AppPath, PathArithmetic as _};
use cmdr_fs::volume::{FolderRoutes, ResolvedVolume, Volume, VolumeId};
use cmdr_operation_log::rollback::VolumeLookup;

use crate::unregistered_volumes::{Unregistered, why_unregistered};
use crate::volume_registry::{app_path_routes_in_folder, app_path_routes_over_its_parent, get_volume_manager};
use cmdr_operations::LinkDoubt;
use cmdr_operations::host::{OperationVolumes, ShareReopening, UnregisteredVolume, VolumeAnswer};

/// The app's `VolumeManager`, plus `unregistered_volumes` for an id it doesn't
/// hold.
pub(crate) struct AppOperationVolumes;

impl VolumeLookup for AppOperationVolumes {
    fn get(&self, volume_id: &VolumeId) -> Option<Arc<dyn Volume>> {
        get_volume_manager().get(volume_id)
    }

    /// The saved-roots rebase (`location::last_roots`): an undo follows the disk to its
    /// root now, as a restored tab does, for an id that is provably one disk.
    fn root_move(&self, volume_id: &VolumeId) -> Option<cmdr_fs::volume::app_paths::RootMove> {
        crate::location::last_roots::root_move(volume_id.as_str())
    }

    /// An original inside an archive is read through the archive's volume, as the extract read it.
    fn serving<'a>(&'a self, volume_id: &'a VolumeId, path: &'a AppPath) -> VolumeAnswer<'a, Option<Arc<dyn Volume>>> {
        Box::pin(async move { get_volume_manager().resolve(volume_id.as_str(), path).await.volume })
    }
}

impl OperationVolumes for AppOperationVolumes {
    fn resolve<'a>(&'a self, volume_id: &'a VolumeId, path: &'a AppPath) -> VolumeAnswer<'a, ResolvedVolume> {
        Box::pin(async move { get_volume_manager().resolve(volume_id.as_str(), path).await })
    }

    fn resolve_folder<'a>(&'a self, volume_id: &'a VolumeId, path: &'a AppPath) -> VolumeAnswer<'a, ResolvedVolume> {
        Box::pin(async move { get_volume_manager().resolve_to_list(volume_id.as_str(), path).await })
    }

    fn routes_over_its_parent(&self, path: &AppPath) -> bool {
        app_path_routes_over_its_parent(path)
    }

    fn routes_in_folder(&self, folder: &AppPath) -> FolderRoutes {
        app_path_routes_in_folder(folder)
    }

    fn path_is_inside_archive<'a>(&'a self, volume_id: &'a VolumeId, path: &'a AppPath) -> VolumeAnswer<'a, bool> {
        Box::pin(async move {
            get_volume_manager()
                .path_is_inside_archive(volume_id.as_str(), path)
                .await
        })
    }

    fn path_crosses_archive_boundary<'a>(
        &'a self,
        volume_id: &'a VolumeId,
        path: &'a AppPath,
    ) -> VolumeAnswer<'a, bool> {
        Box::pin(async move {
            get_volume_manager()
                .path_crosses_archive_boundary(volume_id.as_str(), path)
                .await
        })
    }

    fn share_root_move(&self, volume_id: &VolumeId) -> Option<cmdr_fs::volume::app_paths::RootMove> {
        crate::location::last_roots::share_root_move(volume_id.as_str())
    }

    fn find_by_root(&self, root: &AppPath) -> Option<(VolumeId, Arc<dyn Volume>)> {
        get_volume_manager().find_by_app_root(root)
    }

    fn forget_archive_index(&self, archive_path: &AppPath) {
        get_volume_manager().forget_archive_index(archive_path);
    }

    fn on_folder_listed(&self, listener: Box<dyn Fn(&VolumeId, &AppPath) + Send + Sync>) {
        crate::operations_host::folder_listeners::on_folder_listed(Arc::from(listener));
    }

    fn on_volume_arrival(&self, listener: Box<dyn Fn(&VolumeId) + Send + Sync>) {
        get_volume_manager().on_volume_arrival(move |id| listener(id));
    }

    fn unregistered<'a>(&'a self, volume_id: &'a VolumeId) -> VolumeAnswer<'a, UnregisteredVolume> {
        Box::pin(async move {
            match why_unregistered(volume_id.as_str()).await {
                Unregistered::NotConnected => UnregisteredVolume::NotConnected,
                Unregistered::Gone => UnregisteredVolume::Gone,
            }
        })
    }

    /// A cloud drive's folder that appeared since launch (`crates/cmdr-volumes/src/discovery/cloud_drives.rs`).
    fn adopt_unregistered<'a>(&'a self, volume_id: &'a VolumeId) -> VolumeAnswer<'a, ()> {
        Box::pin(crate::volume_discovery::cloud_drives().adopt_in_time(volume_id.as_str()))
    }

    /// A share by its own id, or by the registered share whose root holds the path (a mount
    /// addressed through the local disk).
    fn share_at(&self, volume_id: &VolumeId, path: &AppPath) -> Option<VolumeId> {
        use cmdr_fs::volume::VolumeScheme;
        if VolumeScheme::of(volume_id.as_str()) == VolumeScheme::Smb {
            return Some(volume_id.clone());
        }
        get_volume_manager()
            .list_volumes_with_handles()
            .into_iter()
            .filter(|(id, volume)| {
                VolumeScheme::of(id.as_str()) == VolumeScheme::Smb && path.starts_with(volume.root())
            })
            // The innermost, where one share is mounted inside another.
            .max_by_key(|(_, volume)| volume.root().wire().len())
            .map(|(id, _)| id)
    }

    fn mounted_share_at(&self, path: &AppPath) -> Option<(VolumeId, String)> {
        crate::network::smb_link_doubt::mounted_share_at(path)
    }

    fn connect_share<'a>(&'a self, volume_id: &'a VolumeId) -> VolumeAnswer<'a, Result<(), LinkDoubt>> {
        Box::pin(crate::network::smb_link_doubt::connect_to_see_links(
            crate::network_host::network(),
            volume_id.as_str(),
        ))
    }

    fn connect_share_soon<'a>(&'a self, volume_id: &'a VolumeId) -> VolumeAnswer<'a, ()> {
        Box::pin(crate::network::smb_link_doubt::connect_soon(
            crate::network_host::network(),
            volume_id.as_str(),
        ))
    }

    fn reopen_share<'a>(&'a self, volume: &'a Arc<dyn Volume>) -> VolumeAnswer<'a, ShareReopening> {
        Box::pin(crate::network::smb_share_back::reopen(
            crate::network_host::network(),
            volume,
        ))
    }

    /// Cmdr's own eject in flight (the ejecting set, every adopted sibling and a timeout's hold
    /// included).
    fn is_ejecting(&self, volume_id: &VolumeId) -> bool {
        crate::volume_lifecycle::eject::is_ejecting(volume_id.as_str())
    }

    fn on_eject_ended(&self, listener: Box<dyn Fn() + Send + Sync>) {
        crate::volume_lifecycle::eject::on_eject_ended(listener);
    }
}

#[cfg(test)]
mod tests {
    use cmdr_fs::app_path;
    use cmdr_fs::testing::test_volume_id;
    use cmdr_fs::volume::root_volume_id;

    use super::*;
    use crate::file_system::volume::InMemoryVolume;
    use crate::volume_registry::test_support::TestVolumeRegistration;

    /// The adapter is the registry, asked live: a volume registered AFTER the
    /// adapter exists is served by it, by id and through `resolve`, and an id
    /// nothing lists reads as gone.
    #[tokio::test]
    async fn the_adapter_answers_from_the_live_registry() {
        let volumes = AppOperationVolumes;
        let volume_id = "test://operations-host/volumes/live";
        assert!(VolumeLookup::get(&volumes, &test_volume_id(volume_id)).is_none());

        let volume: Arc<dyn Volume> = Arc::new(InMemoryVolume::new("Live"));
        let _registration = TestVolumeRegistration::install(volume_id, Arc::clone(&volume));

        let by_id =
            VolumeLookup::get(&volumes, &test_volume_id(volume_id)).expect("registered after the adapter was built");
        assert!(Arc::ptr_eq(&by_id, &volume));
        let path = app_path!("/a/plain/file.txt");
        let resolved = volumes.resolve(&test_volume_id(volume_id), path).await;
        assert!(resolved.volume.as_ref().is_some_and(|v| Arc::ptr_eq(v, &volume)));
        assert_eq!(resolved.path.wire(), "/a/plain/file.txt", "the path comes back as sent");
        assert!(!resolved.is_routed());
        assert!(!volumes.routes_over_its_parent(path));

        assert_eq!(
            volumes
                .unregistered(&test_volume_id("test://operations-host/volumes/nobody"))
                .await,
            UnregisteredVolume::Gone
        );
    }

    /// #2072: a new folder on a cloud drive set up while Cmdr runs answered `VolumeGone` until a
    /// restart. The real adapter under a real engine, on the drive's real folder.
    #[tokio::test]
    async fn a_new_folder_lands_on_a_cloud_drive_nobody_registered() {
        let folder = crate::test_support::TestDir::new("operations_cloud_drive");
        let id = format!("cloud-{}", cmdr_fs::testing::unique_test_id("operations"));
        let _played = crate::volumes::cloud_drives::play_folder(get_volume_manager(), &id, &folder);
        let engine = cmdr_operations::Operations::builder(
            Arc::new(AppOperationVolumes),
            Arc::new(cmdr_operations::host::testing::RecordingEngineEvents::default()),
        )
        .build();
        assert!(
            VolumeLookup::get(&AppOperationVolumes, &test_volume_id(&id)).is_none(),
            "precondition"
        );

        engine
            .create_directory_managed(
                Some(test_volume_id(&id)),
                cmdr_operations::testing::app_path_of(&folder),
                "Reports".to_string(),
                cmdr_operation_log::types::Initiator::User,
            )
            .await
            .expect("the drive is there, so the folder is made");
        assert!(folder.join("Reports").is_dir());
    }

    /// A share answers for what's on its mount whichever volume it's asked through, the innermost
    /// one where a share is mounted inside another, and for nothing beside it.
    #[test]
    fn a_path_on_a_mounted_share_names_the_innermost_share() {
        let dir = crate::test_support::TestDir::new("operations_host_share_at");
        let inner = dir.join("nas").join("inner");
        std::fs::create_dir_all(&inner).expect("mkdir");
        let app = cmdr_operations::testing::app_path_of;
        let share = |name: &str, root: &std::path::Path| {
            let id = cmdr_fs::volume::smb_volume_id("share-at.testnas.local", 445, name);
            let volume = cmdr_local::LocalVolume::local_folder(name, root, crate::volume_host::host());
            (
                id.clone(),
                TestVolumeRegistration::install(id.as_str(), Arc::new(volume)),
            )
        };
        let (outer_id, _outer) = share("outer", &dir.join("nas"));
        let (inner_id, _inner) = share("inner", &inner);

        let volumes = AppOperationVolumes;
        assert_eq!(
            volumes.share_at(&root_volume_id(), &app(&inner.join("x"))),
            Some(inner_id)
        );
        assert_eq!(
            volumes.share_at(&root_volume_id(), &app(&dir.join("nas").join("x"))),
            Some(outer_id)
        );
        assert_eq!(volumes.share_at(&root_volume_id(), &app(&dir.join("nas2"))), None);
    }
}
