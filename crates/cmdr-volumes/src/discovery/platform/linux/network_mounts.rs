//! The GVFS SMB shares as `Network` locations: one row per share folder under
//! `/run/user/<uid>/gvfs/`, which never reaches the mount table. Apart from `smb.rs`, which only
//! parses, so the parser needn't know how a volume ID is minted.

use super::gvfs_shares;
use super::ids::volume_id_for_mount;
use super::smb::parse_gvfs_smb_dirname;
use super::{LocationCategory, LocationInfo};

/// The `Network` location a GVFS SMB share directory publishes, the same row discovery lists
/// it as ([`get_network_mounts`]) and the one `resolve_path_volume_fast` answers for a path
/// inside it, so the two can't name one share two ways.
pub(super) fn gvfs_share_location(path: String, share: String) -> LocationInfo {
    LocationInfo {
        id: volume_id_for_mount(&path),
        name: share.clone(),
        path,
        category: LocationCategory::Network,
        icon: None,
        is_ejectable: true,
        fs_type: None,
        supports_trash: false,
        mount_is_read_only: false,
        is_disk_image: false,
        shares_disk_with_others: false,
        is_cloud_mount: false,
        case_sensitive: crate::discovery::SMB_SHARE_CASE_SENSITIVE,
        connection_state: None,
        pinned: None,
        landing_path: None,
        device_readiness: None,
        usb_speed: None,
        capabilities: None,
        favorite_target: None,
        root_label: Some(share),
        mount_account: None,
        alias_roots: Vec::new(),
    }
}

/// The GVFS SMB shares as network locations, none where GVFS isn't running.
///
/// ❗ Never waits on a frozen `gvfsd-fuse` or a dead server: the volume list and the startup sweep
/// come through here, and a restored tab waits for the sweep. So the folder is read under a limit,
/// with what the watch last saw behind it, and ❌ no share is probed: a `stat` on one goes to its
/// server. A share whose server is gone keeps its row, as on macOS.
pub(super) fn get_network_mounts() -> Vec<LocationInfo> {
    locations_of(gvfs_shares::mounted().unwrap_or_else(gvfs_shares::last_listed))
}

fn locations_of(share_roots: impl IntoIterator<Item = String>) -> Vec<LocationInfo> {
    let mut mounts: Vec<LocationInfo> = share_roots
        .into_iter()
        .filter_map(|path| {
            let gvfs = parse_gvfs_smb_dirname(path.rsplit_once('/')?.1)?;
            Some(gvfs_share_location(path, gvfs.share))
        })
        .collect();
    mounts.sort_by_key(|m| m.name.to_lowercase());
    mounts
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Neither share exists, so a probe of them would leave the list empty, and a probe of one
    /// whose server is gone would hold it up for as long as the server stays quiet.
    #[test]
    fn a_share_is_listed_by_its_name_without_being_probed() {
        let shares = ["share=videos", "share=Photos,user=test_user_1"]
            .map(|share| format!("/run/user/1000/gvfs/smb-share:server=testnas.local,{share}"));
        let locations = locations_of(shares);
        let names: Vec<&str> = locations.iter().map(|location| location.name.as_str()).collect();
        assert_eq!(names, ["Photos", "videos"]);
        assert!(locations.iter().all(|location| location.is_ejectable));
    }
}
