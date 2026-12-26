//! Each app adapter against the real subsystem it answers from, so the seams
//! are proven on both ends and not only through the engine's fakes. The events
//! adapter's matrix is `streaming_reaction_test.rs`, the lease's is
//! `listing_host/tests/streaming_test.rs`, the reading language's is `locale.rs`,
//! and the mount table's is `mounts.rs`. What the FSEvents watch, as the first
//! observer, hears relative to the cache is `listing_host/tests/lifecycle_order_test.rs`'s.

use cmdr_fs::testing::test_volume_id;
use std::sync::Arc;

use crate::host_wiring::listing::index::AppListingIndex;
use crate::host_wiring::listing::volumes::AppVolumes;
use crate::volume_registry::get_volume_manager;
use cmdr_fs::entry::FileEntry;
use cmdr_fs::testing::unique_test_id;
use cmdr_fs::volume::{InMemoryVolume, Volume};
use cmdr_listing::host::{ListingIndex, ListingVolumes, Unregistered};

/// The registry serves what was registered, unrouted, and once it's gone the
/// adapter asks the app why: an id nobody knows is gone, not a server waiting
/// for a connection.
#[tokio::test]
async fn app_volumes_answer_from_the_volume_registry() {
    let volume_id = unique_test_id("adapter-volumes");
    get_volume_manager().register(
        &test_volume_id(&volume_id),
        Arc::new(InMemoryVolume::new("Adapter")) as Arc<dyn Volume>,
    );

    assert!(
        AppVolumes.get(&test_volume_id(&volume_id)).is_some(),
        "a registered volume serves"
    );
    let resolved = AppVolumes.resolve_local_only(&test_volume_id(&volume_id), cmdr_fs::app_path!("/folder"));
    assert!(resolved.volume.is_some() && !resolved.is_routed());
    let resolved = AppVolumes
        .resolve(&test_volume_id(&volume_id), cmdr_fs::app_path!("/folder"))
        .await;
    assert!(resolved.volume.is_some() && !resolved.is_routed());

    get_volume_manager().unregister(&volume_id);
    assert!(AppVolumes.get(&test_volume_id(&volume_id)).is_none());
    assert!(
        matches!(
            AppVolumes
                .unregistered(&test_volume_id(&volume_id), cmdr_fs::app_path!("/no/such/mount"))
                .await,
            Unregistered::Gone
        ),
        "an id nothing serves and nothing explains is gone"
    );
}

/// #2072: opening a cloud drive set up while Cmdr runs ended in "not found" until a restart. Its
/// folder sits on no mount of its own, so only the lookup by id can find it.
#[tokio::test]
async fn a_cloud_drive_nobody_registered_is_adopted_by_the_listing_that_opens_it() {
    let folder = crate::test_support::TestDir::new("adapter-cloud-drive");
    let id = format!("cloud-{}", unique_test_id("adapter"));
    let _played = crate::volumes::cloud_drives::play_folder(get_volume_manager(), &id, &folder);

    let inside = cmdr_operations::testing::app_path_of(&folder.join("Documents"));
    let answer = AppVolumes.unregistered(&test_volume_id(&id), &inside).await;
    let Unregistered::Adopted(volume) = answer else {
        panic!("the drive is there, so the listing gets it");
    };
    assert_eq!(volume.name(), "OneDrive");
}

/// The index adapter reaches the app's drive index, which knows nothing about
/// a volume it never indexed: it leaves a listing's rows as the volume read them.
#[test]
fn the_app_index_leaves_a_volume_it_never_indexed_alone() {
    let volume_id = unique_test_id("adapter-index");
    let mut entries = vec![
        FileEntry::test_row("photos", "/photos", true, false),
        FileEntry::test_row("a.txt", "/a.txt", false, false),
    ];

    AppListingIndex.enrich(&test_volume_id(&volume_id), &mut entries);
    AppListingIndex.verify_directory(&test_volume_id(&volume_id), cmdr_fs::app_path!("/"));

    assert!(
        entries
            .iter()
            .all(|e| e.recursive_size.is_none() && e.recursive_file_count.is_none()),
        "no index sizes for a volume the index never saw: {entries:?}"
    );
}

/// The engine calls observers in registration order, and the app's depend on it:
/// the change watch first, so it disarms before the git portal, the restic
/// snapshot watch, or the index-size router hears a close, then the two virtual
/// views' watches, then index sizes.
#[test]
fn the_app_installs_its_observers_watch_then_git_portal_then_restic_then_index_sizes() {
    let ids: Vec<&str> = crate::host_wiring::listing::observers()
        .iter()
        .map(|observer| observer.id())
        .collect();

    assert_eq!(ids, vec!["fs-watcher", "git-portal", "restic-snapshots", "index-sizes"]);
}
