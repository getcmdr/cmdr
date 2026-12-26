//! The SFTP, WebDAV, S3, and NFS places, as rows in the volume list.
//!
//! The server twin of `device_volumes`: that module turns attached devices into
//! volumes, this one turns SAVED and LIVE servers into them. A server is not
//! plugged in, so nothing else reminds the user it exists; a place that is
//! pinned shows in the switcher greyed until it is opened, and opening it dials.
//!
//! ❗ **Cached state only, never the wire.** The volume list is rebuilt on every
//! `volumes-changed`, so a probe here would turn a refresh into a round of
//! network traffic. The places (`crates/cmdr-network/src/server_places.rs`), the saved shares, and the
//! volume registry are all this reads.
//!
//! ❗ **The list holds every place; the SWITCHER holds the pinned ones.** A
//! volume id with no row is one the app denies exists, and Enter on a Servers row, a
//! restored tab, and a favorite all reach for a row by id. So `pinned` rides on
//! the row and `navigation/volume-grouping.ts` applies the user's cap.
//!
//! ❗ **A `saved` row and the volume it becomes share one id**
//! (`cmdr_fs::volume::sftp_volume_id` / `webdav_volume_id`, the same ids the
//! registry uses), which is what makes a tab on a server restorable: a tab holds
//! `(volumeId, path)`, the switcher shows the same id greyed, and activating
//! either dials the same saved entry.

use cmdr_fs::volume::app_paths::path_is_under;
use cmdr_fs::volume::{ConnectionState, VolumeId};

use crate::volumes::{LocationCategory, LocationInfo};
use cmdr_network::server_places::{ServerPlace, saved_share_name, server_places};

/// The row a place becomes.
///
/// ❗ `is_ejectable: false` and `supports_trash: false`: a server has nothing to
/// unplug (its control says "Disconnect") and no trash to move a file to.
/// `capabilities: None` because enrichment fills that from the registered
/// `Volume` afterwards, which is why the servers arm folds BEFORE it. `pinned`
/// rides along so the SWITCHER can apply the cap without the list hiding an
/// identity from everything else that resolves one.
pub(crate) fn location_from_place(place: ServerPlace) -> LocationInfo {
    LocationInfo {
        id: place.id,
        name: place.name,
        path: place.app_root,
        category: LocationCategory::Network,
        icon: None,
        is_ejectable: false,
        mount_is_read_only: false,
        is_disk_image: false,
        shares_disk_with_others: false,
        is_cloud_mount: false,
        case_sensitive: crate::volumes::SERVER_PLACE_CASE_SENSITIVE,
        fs_type: Some(place.fs_type.to_string()),
        supports_trash: false,
        connection_state: Some(place.state),
        pinned: Some(place.pinned),
        landing_path: place.landing_path,
        device_readiness: None,
        usb_speed: None,
        capabilities: None,
        favorite_target: None,
        root_label: None,
        mount_account: None,
        alias_roots: Vec::new(),
    }
}

/// Appends a row for EVERY SFTP and WebDAV place the app knows: registered,
/// saved, pinned, unpinned alike.
///
/// ❗ **Folded BEFORE `enrich_from_volume_registry`**, which copies `capabilities`
/// and the connection state FROM the registered volume. Anything appended after
/// it ships `capabilities: None`, and the pane falls back to per-kind defaults
/// instead of what the backend actually offers.
///
/// ❗ **The pin filters the SWITCHER, not this list.** The volume list is what
/// says a volume id exists: Enter on a Servers row, a restored tab, a favorite, and the
/// pane's own lookup all reach for a row by id, and an unpinned server with no
/// row is an id that resolves to nothing and a pane that lands on the boot disk.
/// So every place gets a row carrying its own `pinned`, and
/// `navigation/volume-grouping.ts` is where the user's cap is applied.
pub(crate) fn append_server_volumes(volumes: &mut Vec<LocationInfo>) {
    volumes.extend(
        server_places(crate::network_host::network().live.registry)
            .into_iter()
            .map(location_from_place),
    );
    fold_saved_smb_shares(volumes, cmdr_network::known_shares::saved_shares(), |id| {
        crate::volume_registry::get_volume_manager().get(id).is_some()
    });
}

/// Folds the saved SMB shares (`crates/cmdr-network/DETAILS.md` § "Saved SMB shares") into the list.
///
/// - A share that is mounted keeps its mount row, which is the live truth; a
///   PINNED one gets `pinned: Some(true)` on it, so the switcher's menu offers
///   Unpin. ❗ An unpinned one is left `None`, ❌ never `Some(false)`: on Linux a
///   mount row carries no connection state, and the switcher's "live or pinned"
///   rule would drop it (`navigation/volume-grouping.ts`).
/// - One that isn't gets a `saved` row at its last mount path, carrying its own
///   pin, the way an SFTP place does, so a pin, a tab, and a Servers row's Enter all have
///   an id to land on. ❗ Not while its volume is REGISTERED: a mount the local
///   listing hasn't caught up with (a `discoveryPending` payload) must not read
///   as a place to dial.
/// - One no mount went through has no id and no path, so it has no row.
fn fold_saved_smb_shares(
    volumes: &mut Vec<LocationInfo>,
    shares: Vec<cmdr_network::known_shares::KnownNetworkShare>,
    is_registered: impl Fn(&str) -> bool,
) {
    for share in shares {
        let name = saved_share_name(&share);
        let (Some(id), Some(mount_path)) = (share.volume_id, share.mount_path) else {
            continue;
        };
        if let Some(mounted) = volumes.iter_mut().find(|volume| volume.id.as_str() == id) {
            if share.pinned {
                mounted.pinned = Some(true);
            }
            continue;
        }
        // ❗ Except an in-app-only share: it has no mount-table row to find
        // above and never will, so while its volume is registered the row
        // below IS its switcher row (enrichment copies its live connection
        // state and capabilities onto it), and while it isn't, the same row
        // is its saved row. One row builder serves both states.
        if is_registered(&id) && !cmdr_network::smb_in_app_only::is_in_app_root(&mount_path) {
            continue;
        }
        volumes.push(LocationInfo {
            name,
            root_label: Some(share.share_name.clone()),
            mount_account: None,
            alias_roots: Vec::new(),
            // Text from the saved-shares store.
            id: VolumeId::from_wire(id),
            path: mount_path,
            category: LocationCategory::Network,
            icon: None,
            is_ejectable: false,
            mount_is_read_only: false,
            is_disk_image: false,
            shares_disk_with_others: false,
            is_cloud_mount: false,
            case_sensitive: crate::volumes::SMB_SHARE_CASE_SENSITIVE,
            fs_type: Some("smbfs".to_string()),
            supports_trash: false,
            connection_state: Some(ConnectionState::Saved),
            pinned: Some(share.pinned),
            landing_path: None,
            device_readiness: None,
            usb_speed: None,
            capabilities: None,
            favorite_target: None,
        });
    }
}

/// The server volume an `sftp://`, `webdav://`, `s3://`, or `nfs://` path belongs to,
/// registered or merely saved.
///
/// ❗ **The most specific root wins.** An S3 account's root place
/// (`s3://key@host:443/`) and its bucket places (`…/photos`) spell one object
/// the same way, so a path in a bucket is under both; the bucket place, the
/// longer root, is the one it names. Every other protocol has one place per
/// account, where this changes nothing.
///
/// ❗ **This never dials.** Resolving says WHERE a path lives; activating the
/// row is what brings it to life. A dial here would make every restored server
/// tab connect at launch, which is exactly what a saved row exists to avoid. The
/// neighbouring `adb://` arm in `location/path_volume.rs` answers from the cached
/// device row the same way.
pub(crate) fn server_volume_for_path(path: &str) -> Option<LocationInfo> {
    server_places(crate::network_host::network().live.registry)
        .into_iter()
        .filter(|place| path_is_under(path, &place.app_root))
        .max_by_key(|place| place.app_root.trim_end_matches('/').len())
        .map(location_from_place)
}

#[cfg(test)]
#[path = "server_volumes_test.rs"]
mod server_volumes_test;
