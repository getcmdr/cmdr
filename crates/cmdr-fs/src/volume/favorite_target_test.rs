use super::*;

#[test]
fn discovery_seeds_the_target_from_the_store() {
    let stored = FavoriteVolume {
        id: "smb-testshare-0123".to_string(),
        root: "/Volumes/testshare".to_string(),
        name: "testshare on testnas.local".to_string(),
    };
    let target = FavoriteTarget::discovered(Some(stored.clone()), OnDisk::No);
    assert_eq!(target.volume_id.as_deref(), Some("smb-testshare-0123"));
    assert_eq!(target.volume_name.as_deref(), Some("testshare on testnas.local"));
    assert_eq!(target.reach, FavoriteReach::NotFound);
    assert_eq!(target.discovered.stored, Some(stored));
    assert_eq!(
        FavoriteTarget::discovered(None, OnDisk::Unchecked).reach,
        FavoriteReach::Ready
    );
}

/// The wire shape the frontend switches on. ❗ `discovered` never crosses.
#[test]
fn the_target_serializes_camel_case_with_a_kind_tag_and_no_discovery_facts() {
    let target = FavoriteTarget {
        reach: FavoriteReach::Unplugged {
            device: UnpluggedKind::Phone,
            reason: Some(DeviceUnavailableReason::Offline),
        },
        ..FavoriteTarget::discovered(None, OnDisk::Yes)
    };
    assert_eq!(
        serde_json::to_value(&target).expect("serialize"),
        serde_json::json!({
            "volumeId": null,
            "volumeName": null,
            "volumeRoot": null,
            "reach": { "kind": "unplugged", "device": "phone", "reason": "offline" },
        })
    );
    assert_eq!(
        serde_json::to_value(FavoriteReach::AccessOff {
            backend: DeviceBackend::Adb
        })
        .expect("serialize"),
        serde_json::json!({ "kind": "access_off", "backend": "adb" })
    );
    assert_eq!(
        serde_json::to_value(FavoriteReach::NotFound).expect("serialize"),
        serde_json::json!({ "kind": "not_found" })
    );
}
