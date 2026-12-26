//! One row of the location list: a volume, a cloud drive, a server place, or a favorite, as every
//! OS's discovery publishes it and the frontend reads it. Vocabulary alone: finding the rows is the
//! app's (`apps/desktop/src-tauri/src/volumes/`).
//!
//! ❗ The doc comments on these types reach `bindings.ts`, so editing one is a bindings diff.

use serde::{Deserialize, Serialize};

use super::canonical_root::MountRootCandidate;
use super::published_locations::PublishedLocation;
use super::{
    ConnectionState, DeviceReadiness, FavoriteTarget, UsbSpeed, VolumeCapabilities, VolumeId, stored_volume_id,
};

/// What the synthetic `Servers` volume row is called: the row that opens the Servers list.
///
/// This is the name agents see in every UI language (this row's own `VolumeInfo` in
/// `commands/volumes.rs`, the MCP volumes resource, and `crates/cmdr-tools/src/actions/nav.rs`'s selector), and it
/// equals the English `fileExplorer.navigation.networkVolume` catalog value. It says nothing about
/// where a pane is: the frontend pushes its UI language's word, so that's told by the id, `network`.
///
/// The GROUP the row sits in is still called "Network"
/// (`fileExplorer.navigation.groupNetwork`), and the row's path is still the
/// `smb://` sentinel: the label grew up, the identity didn't.
pub const SERVERS_VOLUME_NAME: &str = "Servers";

/// Category of a location item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
#[expect(
    missing_docs,
    reason = "a doc comment here lands in `bindings.ts`, and the names say it"
)]
pub enum LocationCategory {
    Favorite,
    MainVolume,
    AttachedVolume,
    CloudDrive,
    Network,
    MobileDevice,
}

/// Information about a location (volume, folder, or cloud drive).
///
/// Serialized Rust → frontend. It also derives `Deserialize` because it rides inside
/// the typed `volumes-changed` event payload (`VolumesChanged`), and `tauri_specta::Event`
/// requires the payload (and its nested types) to round-trip.
/// Fields serialized as explicit `null` when absent so specta's `validate_exported_command`
/// accepts the type in Unified mode.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
#[expect(
    missing_docs,
    reason = "a doc comment here lands in `bindings.ts`, and the bare fields' names say it"
)]
pub struct LocationInfo {
    // Text on the wire. The attribute pair is what lets the event payload round-trip: a
    // `VolumeId` has no `Deserialize`, and a field with a serde codec has to name its wire
    // type for specta. (Not a doc comment: that would land in `bindings.ts`.)
    #[serde(with = "stored_volume_id")]
    #[specta(type = String)]
    pub id: VolumeId,
    pub name: String,
    pub path: String,
    pub category: LocationCategory,
    /// Base64-encoded WebP.
    pub icon: Option<String>,
    pub is_ejectable: bool,
    /// Filesystem type from `statfs` (for example, "apfs", "hfs", "smbfs").
    pub fs_type: Option<String>,
    /// Whether this volume supports macOS trash. Derived from `fs_type`.
    pub supports_trash: bool,
    /// Whether the MOUNT behind this location refuses writes right now: a read-only `.dmg`, a
    /// write-protected card, an MTP device reporting locked storage. From `MNT_RDONLY` via
    /// `read_only_from_statfs` for real mounts. Powers the 🔒 indicator and the copy/move write
    /// guard.
    ///
    /// Orthogonal to `capabilities.backend_can_write`, which answers whether the BACKEND serving
    /// this volume implements mutations at all. Both combinations happen: a writable backend on a
    /// read-only mount, and a read-only backend (`ArchiveVolume`) on a perfectly writable disk.
    pub mount_is_read_only: bool,
    /// Whether this volume is backed by a mounted disk image (a `.dmg`). Disk images are
    /// transient install-style mounts: the UI suppresses indexing (badge + first-connect
    /// prompt) and both free-space bars for them. Detected via DiskArbitration; see
    /// `disk_image::is_disk_image_mount`. Always `false` off macOS and for non-volume locations.
    pub is_disk_image: bool,
    /// Whether another switcher row sits on this volume's physical disk, so Eject leaves the disk
    /// attached and the row's menu also offers "Eject all". Set only by the listing
    /// (`volume_listing::complete`), since no one row can answer it.
    pub shares_disk_with_others: bool,
    /// Whether a cloud provider's own filesystem serves this mount (pCloud's `pcloudfs`,
    /// CloudMounter, …), so every entry read costs a round trip to that provider's daemon.
    /// Groups the row under CLOUD and, like `is_disk_image`, suppresses the index affordances:
    /// a drive index here would walk the provider's whole service to build something another
    /// device's sync invalidates. Set by `is_cloud_provider_mount` in BOTH `get_attached_volumes`
    /// and `resolve_path_volume_fast`, or the two drift.
    ///
    /// ❗ `false` for a `~/Library/CloudStorage` folder, which is an ordinary directory on the
    /// data volume that the cloud-drive arm publishes and the index reads at local speed.
    pub is_cloud_mount: bool,
    /// Whether names here tell `Test_user_1` from `test_user_1`: what the frontend's path and name
    /// comparisons follow wherever typed text meets this volume's listing
    /// (`apps/desktop/src/lib/path/grammar.ts`). ❗ The VOLUME's property, ❌ never
    /// inferred from the OS: a local disk answers its OS arm's
    /// `LOCAL_DISK_CASE_SENSITIVE`, and a share, a phone, and a server place each
    /// answer their own const beside `DEFAULT_VOLUME_ID`.
    pub case_sensitive: bool,
    /// How live this volume's SESSION is: the switcher dot, the pane's connect
    /// views, and the reconnect subscription all read it. Set for every volume a
    /// connecting backend serves (SMB, SFTP, WebDAV, ADB) plus a saved-but-not-
    /// connected server; `None` for a local disk, a favorite, and the `Servers` row.
    /// ❗ Not an "is this SMB" test — that is `Volume::backend_kind()`, backend-side.
    pub connection_state: Option<ConnectionState>,
    /// Whether the DEVICE behind this row is reachable, which is a different
    /// question from how live a session is. Set by the device providers only: a
    /// phone waiting for its "Allow USB debugging?" tap is present and must never
    /// start a reconnect backoff. `None` for everything that isn't a device.
    /// Whether this place belongs in the volume SWITCHER: the user's own cap on
    /// how many saved things crowd their disks. `Some` only on a server place
    /// (`server_volumes.rs`), which is the only row the cap applies to; `None`
    /// on a local disk, a favorite, and a mounted SMB share, all of which show
    /// unconditionally.
    ///
    /// ❗ The listing publishes EVERY saved place regardless, because a volume id
    /// with no row is one the app denies exists (Enter on a Servers row and a restored tab
    /// both land on an id). Hiding is `navigation/volume-grouping.ts`'s job, and
    /// this field is what it reads.
    pub pinned: Option<bool>,
    /// Where opening this place lands, as an app path, when that isn't `path`: a
    /// server place's saved start folder (`server_volumes.rs`). `None` lands at
    /// `path`, and every row that isn't a server place carries `None`.
    ///
    /// ❗ Rides on the row so a pane picking a saved place goes straight to its
    /// landing without asking the store, and so the switcher and the pane read
    /// one spelling of it.
    pub landing_path: Option<String>,
    pub device_readiness: Option<DeviceReadiness>,
    /// Negotiated USB link speed. Set only for MTP/mobile volumes; everything
    /// else carries `None`. Frontend maps to a label like "USB 3.2 Gen 1" and a
    /// theoretical max MB/s for the volume switcher.
    pub usb_speed: Option<UsbSpeed>,
    /// What the backend registered for this volume can do (writable? can it be a
    /// copy source?), straight from `Volume::capabilities()`, so the frontend
    /// never re-derives capability from an id, an `fsType`, or a category.
    /// `None` when no backend is registered for this id (a favorite, or a volume
    /// discovery found before registration): the frontend falls back to its
    /// per-kind defaults. Filled by `enrich_from_volume_registry`, never by a
    /// discovery constructor.
    pub capabilities: Option<VolumeCapabilities>,
    /// Present only on a favorite row: which volume it lives on and whether a pick can get there
    /// (`favorites/target.rs`). `None` on every other row.
    pub favorite_target: Option<FavoriteTarget>,
    /// What a tab at this volume's root is called, when the mount directory's
    /// name isn't it: an SMB share's own name. `None` everywhere else, where the
    /// root folder's name is the label.
    ///
    /// ❗ A share whose name another server's mount already holds is mounted at a
    /// disambiguated path (`/Volumes/public-1`), and its tab read "public-1" while
    /// the header said "public on localhost:11482".
    pub root_label: Option<String>,
    /// The account a mounted SMB share is signed in as right now, as the mount
    /// table records it (`GUEST` for a guest mount). `None` for everything else.
    ///
    /// ❗ The LIVE account, which the Servers list shows while a share is connected: the saved
    /// row's account is for the next connect, and showing it read "Connected … as
    /// otheruser" over a mount signed in as testuser.
    pub mount_account: Option<String>,
    /// Other spellings of this row's root, as app paths: each names the very folder `path`
    /// names, so `<alias>/x` is `<path>/x`. A mapped drive's UNC root and a second letter on the
    /// same share or folder (Windows, `windows_volume_ids::alias_roots_of`), a share's second
    /// mount (macOS, `/Volumes/testshare-1`, `mounts.rs::attached_volumes_in`). Empty on most
    /// rows. The frontend homes a path typed or navigated below one onto this row, synchronously
    /// (`volume-holding.ts`, #1391).
    ///
    /// ❌ Never a folder where a lettered volume is mounted again (`C:/x/dmount` for `D:`): that's
    /// a folder of the drive holding it (`DETAILS.md` § "Windows: a volume per drive", #1385).
    /// ❌ Never a mount that sits at another depth of the same filesystem (a share mounted at a
    /// subfolder): its `x` isn't the row's `x`.
    pub alias_roots: Vec<String>,
}

/// Lets discovery collapse a doubly-mounted filesystem down to one published
/// location ([`super::canonical_root`]).
impl MountRootCandidate for LocationInfo {
    fn volume_id(&self) -> &str {
        self.id.as_str()
    }

    fn mount_root(&self) -> &str {
        &self.path
    }
}

impl PublishedLocation for LocationInfo {
    fn location_id(&self) -> &str {
        self.id.as_str()
    }

    fn location_path(&self) -> &str {
        &self.path
    }

    fn is_favorite(&self) -> bool {
        self.category == LocationCategory::Favorite
    }
}

#[cfg(test)]
#[path = "location_test.rs"]
mod tests;
