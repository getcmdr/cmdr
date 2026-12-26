//! What the app hands `cmdr-suggested-ops`.

use crate::test_support::place_in_lib_rs as place;

/// A selector can end in a delete, so its matches hang off the boot disk's own root (`C:/` on Windows),
/// and a volume that isn't mounted has none: a match without its root would name the boot disk's file.
#[test]
fn a_selectors_matches_hang_off_the_volume_they_are_on() {
    let index = super::drive_index();
    assert_eq!(
        (index.mount_root)(cmdr_index::ROOT_VOLUME_ID),
        crate::search::volumes::boot_mount_root()
    );
    assert_eq!((index.mount_root)("drive-nobody-mounted"), None);
}

/// A proposal made before the app connects counts nowhere and reaches no window.
#[test]
fn the_app_connects_before_anything_can_propose() {
    let connected = place("suggested_ops::connect(app.handle()");
    for later in ["agent::start(", "mcp::start_mcp_server_background("] {
        assert!(
            connected < place(later),
            "`{later}` comes before the suggestions are connected"
        );
    }
}
