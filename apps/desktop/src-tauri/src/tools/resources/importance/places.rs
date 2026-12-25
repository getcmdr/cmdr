//! Which store holds a folder a `cmdr://importance` query names, and how that store spells it.
//! The path joins themselves are `location/store_path.rs`'s.

use std::path::Path;

use cmdr_fs::volume::VolumeId;
use cmdr_index::ROOT_VOLUME_ID;
use cmdr_index::importance::read::scored_volume_ids;

use crate::location::resolve::{LocationInput, VolumeFacts, resolve};
use crate::location::store_path::{from_store_path, to_store_path};

/// The boot disk as the app names it. Its store starts at the disk's root, so on Windows
/// a row reads `/Users/test_user_1/Documents` for `C:/Users/test_user_1/Documents`: every path that enters
/// or leaves that store crosses here. On macOS and Linux the root is `/` and nothing moves.
///
/// Every OTHER volume's rows stay in their store's own space (share-relative), which is
/// also how `&volume=` + `&under=` address them.
#[derive(Debug, Clone)]
pub(crate) struct BootDisk {
    /// Where its paths start: `/`, or `C:/`.
    pub(super) root: String,
    /// The user's home folder, wherever it is.
    pub(super) home: Option<String>,
}

impl BootDisk {
    /// This machine's.
    pub(super) fn here() -> Self {
        Self {
            root: cmdr_fs::mount_layout::boot_volume_root(),
            home: cmdr_fs::tilde::home_folder(),
        }
    }

    /// `path` as `volume_id`'s store keeps it. A path off the boot disk comes back as is:
    /// it has no row there, and its name can still say why it floors.
    pub(super) fn store_path_on(&self, volume_id: &str, path: &str) -> String {
        match volume_id {
            ROOT_VOLUME_ID => to_store_path(path, &self.root).unwrap_or_else(|| path.to_string()),
            _ => path.to_string(),
        }
    }

    /// The home folder as the boot disk's store keeps it; empty with no home folder there.
    pub(super) fn home_in_store(&self) -> String {
        self.home
            .as_deref()
            .and_then(|home| to_store_path(home, &self.root))
            .unwrap_or_default()
    }

    /// A store row's path as the app names it.
    pub(super) fn app_path_of(&self, volume_id: &str, store_path: &str) -> String {
        match volume_id {
            ROOT_VOLUME_ID => from_store_path(store_path, &self.root).unwrap_or_else(|| store_path.to_string()),
            _ => store_path.to_string(),
        }
    }

    /// The store scope of a query's `&volume=` and `&under=`. A path with this disk's drive
    /// letter names one volume, so it reads that store alone: `/Users` without its `C:` is a
    /// folder on every drive. Where the root is `/`, the query is a store scope already.
    pub(super) fn store_scope(&self, volume: Option<&str>, under: Option<&str>) -> (Option<String>, Option<String>) {
        let as_sent = || (volume.map(str::to_string), under.map(str::to_string));
        if self.root == "/" || volume.is_some_and(|id| id != ROOT_VOLUME_ID) {
            return as_sent();
        }
        match under.and_then(|under| to_store_path(under, &self.root)) {
            Some(in_store) => (Some(ROOT_VOLUME_ID.to_string()), Some(in_store)),
            None => as_sent(),
        }
    }
}

/// A folder on a volume other than the boot disk, as that volume's store keeps it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct OnAnotherDisk {
    pub(super) volume_id: VolumeId,
    pub(super) in_store: String,
}

/// Where `app_path` sits when a connected drive or share holds it (`/Volumes/backup/photos`,
/// `E:/photos`), by the resolver the `folder_importance` tool asks. `None` on the boot disk,
/// for a path no connected volume holds, and for a volume with no store of its own (a cloud
/// folder the boot disk's store scores).
pub(super) fn on_another_disk(data_dir: &Path, facts: &VolumeFacts, app_path: &str) -> Option<OnAnotherDisk> {
    let input = LocationInput {
        volume_id: None,
        path: app_path.to_string(),
    };
    let placed = resolve(facts, &input).ok()?;
    let volume_id = VolumeId::from_wire(placed.location.volume_id);
    if volume_id.as_str() == ROOT_VOLUME_ID || !scored_volume_ids(data_dir).contains(&volume_id) {
        return None;
    }
    let in_store = to_store_path(&placed.location.path, &placed.root)?;
    Some(OnAnotherDisk { volume_id, in_store })
}
