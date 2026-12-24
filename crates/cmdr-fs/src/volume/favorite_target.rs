//! Where a favorite row points and whether a pick gets there, as a [`LocationInfo`] carries it.
//! Vocabulary alone: how the two stages of the listing fill it in is the app's
//! (`apps/desktop/src-tauri/src/favorites/target.rs`).
//!
//! ❗ The doc comments on the serialized types reach `bindings.ts`, so editing one is a bindings
//! diff.
//!
//! [`LocationInfo`]: super::LocationInfo

use serde::{Deserialize, Serialize};

use super::DeviceUnavailableReason;

/// Present only on a favorite row: where it points, and whether a pick can get there.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct FavoriteTarget {
    /// The volume the favorite lives on: the stored one, or the one the reach pass claimed for a
    /// legacy entry. `None` when nothing can say.
    pub volume_id: Option<String>,
    /// The volume's row name when it has a row, else the name stored with the favorite.
    pub volume_name: Option<String>,
    /// The volume's root as published NOW: the `volumePath` a pick enters with. `None` when the
    /// volume has no row.
    pub volume_root: Option<String>,
    /// Whether a pick gets there, and if not, why.
    pub reach: FavoriteReach,
    /// What discovery saw, for the reach pass. ❌ Never serialized: it's the listing's own
    /// bookkeeping between its two stages.
    #[serde(skip)]
    pub discovered: Discovered,
}

/// What discovery hands the reach pass about one favorite.
// DEFAULT-OK: no stored volume and nobody looked, which is what a target read back from an event
// payload knows (`#[serde(skip)]`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Discovered {
    /// The volume `favorites.json` holds for it, `None` on an unclaimed legacy entry.
    pub stored: Option<FavoriteVolume>,
    /// Whether discovery saw the folder, at the path the store holds.
    pub on_disk: OnDisk,
}

/// Whether discovery saw a favorite's folder on disk.
// DEFAULT-OK: `Unchecked` says nobody looked, never that the folder is or isn't there.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum OnDisk {
    /// It's there.
    Yes,
    /// The folder isn't there, on a local disk that answered.
    No,
    /// Taken on trust without a look: a TCC-protected folder while the Full Disk Access gate is
    /// pending (a stat there raises a popup). Those are home folders on the local disk, present on
    /// essentially every account, so this counts as seen: it reads `Ready` and lets the boot volume
    /// claim a legacy entry. ❗ Without it, the seeded `~/Desktop` read "not found" all through
    /// onboarding.
    Assumed,
    /// Nobody looked: a scheme path or a folder on a network mount (a stat there can hang).
    #[default]
    Unchecked,
}

/// Which volume a favorite's folder lives on, as it was when last seen live.
///
/// ❗ The id is the identity, exactly as a tab's `volumeId` is: a saved share or server and its
/// live volume share it, so a favorite on an offline place still names the row that dials it.
/// `path` is spelled relative to `root`, which is what lets the listing rebase a mount-rooted
/// favorite when its volume comes back at another mount point.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct FavoriteVolume {
    /// The registry id (`cmdr_fs::volume::ids`, `mtp_ids`), ❌ never derived here.
    pub id: String,
    /// The volume's root when the favorite was added or last claimed: what `path` is under.
    pub root: String,
    /// What the volume was called then, for wording a pick when the volume has no row at all
    /// (an unplugged phone, a forgotten server).
    pub name: String,
}

/// Whether a pick of a favorite gets there, and if not, why. One decision site: `favorites/reach.rs`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(tag = "kind", rename_all = "snake_case", rename_all_fields = "camelCase")]
pub enum FavoriteReach {
    /// The volume is live: a pick opens the folder.
    Ready,
    /// The volume is a saved place that isn't connected (an unmounted share, a saved server, a
    /// dropped or signed-out session, a phone not dialed yet or waiting for "Allow"): a pick
    /// enters it and the pane's own connect view dials.
    Connects,
    /// The device or drive isn't there.
    Unplugged {
        /// What's missing, for the words.
        device: UnpluggedKind,
        /// Why a listed device can't be used, when that's the story.
        reason: Option<DeviceUnavailableReason>,
    },
    /// The backend that would reach it is switched off in Settings.
    AccessOff {
        /// Which one.
        backend: DeviceBackend,
    },
    /// Nothing saved knows how to dial the volume any more (a forgotten share or server). The
    /// same place coming back revives the favorite with no migration.
    Forgotten,
    /// The folder isn't there, or nothing can say which volume it was on.
    NotFound,
}

/// What an [`FavoriteReach::Unplugged`] favorite is waiting for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum UnpluggedKind {
    /// A local drive (or a non-SMB network mount) that isn't mounted.
    Drive,
    /// A phone that isn't connected, or is listed but can't be used.
    Phone,
    /// The phone is connected, but this storage on it isn't (an SD card swapped out).
    Storage,
}

/// Which device backend an [`FavoriteReach::AccessOff`] favorite needs switched on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum DeviceBackend {
    /// Phones and cameras over MTP.
    Mtp,
    /// Android devices over ADB.
    Adb,
}

impl FavoriteTarget {
    /// The target discovery publishes before the reach pass: the stored volume, and a provisional
    /// reach from what it saw (`NotFound` for a folder that's gone, `Ready` otherwise).
    pub fn discovered(stored: Option<FavoriteVolume>, on_disk: OnDisk) -> Self {
        Self {
            volume_id: stored.as_ref().map(|volume| volume.id.clone()),
            volume_name: stored.as_ref().map(|volume| volume.name.clone()),
            volume_root: None,
            reach: match on_disk {
                OnDisk::No => FavoriteReach::NotFound,
                OnDisk::Yes | OnDisk::Assumed | OnDisk::Unchecked => FavoriteReach::Ready,
            },
            discovered: Discovered { stored, on_disk },
        }
    }
}

#[cfg(test)]
#[path = "favorite_target_test.rs"]
mod tests;
