use super::*;
use cmdr_fs::volume::{favorite_volume_id, network_volume_id, root_volume_id, smb_volume_id};

fn row(id: VolumeId) -> LocationInfo {
    LocationInfo {
        id,
        name: "Test".to_string(),
        path: "/tmp/model-test".to_string(),
        category: LocationCategory::AttachedVolume,
        icon: None,
        is_ejectable: false,
        fs_type: None,
        supports_trash: false,
        mount_is_read_only: false,
        is_disk_image: false,
        shares_disk_with_others: false,
        is_cloud_mount: false,
        case_sensitive: false,
        connection_state: None,
        pinned: None,
        landing_path: None,
        device_readiness: None,
        usb_speed: None,
        capabilities: None,
        favorite_target: None,
        root_label: None,
        mount_account: None,
        alias_roots: Vec::new(),
    }
}

/// The frontend compares a row's `id` with the text in saved tabs, favorites, and last-used
/// paths, and `volumes-changed` has to read its own payload back.
#[test]
fn a_rows_id_is_the_same_plain_string_on_the_wire_and_back() {
    let smb = smb_volume_id("testnas.local", 445, "public");
    let smb_text = smb.to_string();
    for (id, text) in [
        (root_volume_id(), "root"),
        (network_volume_id(), "network"),
        (favorite_volume_id("f1"), "fav-f1"),
        (smb, smb_text.as_str()),
    ] {
        let json = serde_json::to_value(row(id.clone())).expect("a row serializes");
        assert_eq!(json["id"], serde_json::json!(text));
        let back: LocationInfo = serde_json::from_value(json).expect("a row reads its own payload");
        assert_eq!(back.id, id);
    }
}
