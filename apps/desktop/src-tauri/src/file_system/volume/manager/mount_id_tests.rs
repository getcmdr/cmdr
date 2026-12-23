//! What [`mount_id_for_path`](super::VolumeManager::mount_id_for_path) answers,
//! which is the one question the mount-root registry gets wrong in a way nothing
//! else notices: the longest-ancestor race, and the routed volumes that must not
//! enter it.
//!
//! The two shipping routed backends have their own cells beside their routes
//! (`archive_routing.rs`, `git_routing.rs`); what lives here is the rule itself.

use super::VolumeManager;
use cmdr_fs::testing::test_volume_id;
use std::sync::Arc;

#[test]
fn mount_id_for_path_returns_longest_non_root_ancestor() {
    use cmdr_local::LocalVolume;

    let manager = VolumeManager::new();
    manager.register(
        &test_volume_id("root"),
        Arc::new(LocalVolume::local_folder("Root", "/", crate::volume_host::host())),
    );
    manager.register(
        &test_volume_id("ext"),
        Arc::new(LocalVolume::local_folder(
            "Ext",
            "/Volumes/X",
            crate::volume_host::host(),
        )),
    );
    manager.register(
        &test_volume_id("nested"),
        Arc::new(LocalVolume::local_folder(
            "Nested",
            "/Volumes/X/Y",
            crate::volume_host::host(),
        )),
    );

    // A path under the external mount routes to it, never to `root`.
    assert_eq!(manager.mount_id_for_path("/Volumes/X/sub"), Some(test_volume_id("ext")));
    // A nested mount wins over its parent (longest ancestor).
    assert_eq!(
        manager.mount_id_for_path("/Volumes/X/Y/deep"),
        Some(test_volume_id("nested"))
    );
    // The mount root itself matches.
    assert_eq!(manager.mount_id_for_path("/Volumes/X"), Some(test_volume_id("ext")));
    // A component-boundary sibling is NOT a false prefix hit.
    assert_eq!(manager.mount_id_for_path("/Volumes/XY/z"), None);
    // A boot-disk path matches only `root` (skipped) → None.
    assert_eq!(manager.mount_id_for_path("/Users/me"), None);
    // A sent trailing `/` names the same place.
    assert_eq!(
        manager.mount_id_for_path("/Volumes/X/sub/"),
        Some(test_volume_id("ext"))
    );
}

/// Whole names, read as an app path: text that names no place (a `..`, which the typed-path
/// door answers before anything asks here, or relative text) belongs to no mount, so a
/// `/Volumes/X/../Y` can't be placed on `X` by its spelling alone.
#[test]
fn mount_id_for_path_places_no_text_that_names_no_place() {
    use cmdr_local::LocalVolume;

    let manager = VolumeManager::new();
    manager.register(
        &test_volume_id("ext"),
        Arc::new(LocalVolume::local_folder(
            "Ext",
            "/Volumes/X",
            crate::volume_host::host(),
        )),
    );

    assert_eq!(manager.mount_id_for_path("/Volumes/X/../Y/z"), None);
    assert_eq!(manager.mount_id_for_path("Volumes/X/z"), None);
    assert_eq!(manager.mount_id_for_path(""), None);
}

/// The steal this rule prevents: a routed volume's root is a path INSIDE a
/// real mount, so it wins the longest-ancestor race for everything under it,
/// and a drive-index read or an `inspect_file` lands on a mount with no
/// index. Pinned against a STUB that only declares the capability, ❌ never
/// against `ArchiveVolume` or `GitPortalVolume`: the rule has to hold for the
/// next routed backend, which such a cell couldn't say. (The two shipping
/// backends have their own cells beside their routes.)
#[test]
fn mount_id_for_path_skips_any_volume_that_routes_over_a_parent() {
    use crate::file_system::volume::InMemoryVolume;
    use cmdr_local::LocalVolume;

    let manager = VolumeManager::new();
    manager.register(
        &test_volume_id("ext"),
        Arc::new(LocalVolume::local_folder(
            "Ext",
            "/Volumes/X",
            crate::volume_host::host(),
        )),
    );
    manager.register(
        &test_volume_id("routed"),
        Arc::new(
            InMemoryVolume::new("Routed")
                .with_root("/Volumes/X/thing")
                .routing_over_a_parent(),
        ),
    );

    // The deeper root would win on length alone; the declaration is what
    // keeps the path with the volume that physically holds it.
    assert_eq!(
        manager.mount_id_for_path("/Volumes/X/thing/inside"),
        Some(test_volume_id("ext"))
    );

    // And a volume that does NOT declare it is an ordinary nested mount.
    manager.register(
        &test_volume_id("nested"),
        Arc::new(InMemoryVolume::new("Nested").with_root("/Volumes/X/mounted")),
    );
    assert_eq!(
        manager.mount_id_for_path("/Volumes/X/mounted/inside"),
        Some(test_volume_id("nested"))
    );
}
