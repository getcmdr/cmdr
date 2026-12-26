//! What the network needs of the app around it, in one value.
//!
//! ❗ For the border: what the app calls takes this when it uses most of it. Inside, a function
//! takes the fields it uses (`&VolumeManager`, `&LiveVolumes`, `&dyn SecretStore`, the folder),
//! ❌ never the whole value for one of them.

use std::path::PathBuf;
use std::sync::Arc;

use cmdr_fs::volume::FavoriteVolume;
use cmdr_fs::volume::host::VolumeHost;
use cmdr_secrets::SecretStore;

use super::events::NetworkEvents;
use super::live_volumes::LiveVolumes;

/// The app's answers. Cheap to clone, so a background task takes its own.
#[derive(Clone)]
pub struct FromApp {
    /// The registry, and who hears when a volume in it changes.
    pub live: LiveVolumes,
    /// What a volume is built with, and through it the runtime, the open listings, and the
    /// drive index.
    pub host: VolumeHost,
    /// Who hears about hosts, and about a share left on the kernel mount.
    pub events: Arc<dyn NetworkEvents>,
    /// Where passwords are kept.
    pub secrets: Arc<dyn SecretStore>,
    /// The app's data folder. `None` when it couldn't be made: nothing is saved then.
    pub data_dir: Option<PathBuf>,
    /// What this run of the app is.
    pub run: ThisRun,
    /// Points the favorites on the share that had this volume id at its new volume. Writes a file.
    pub favorites_follow: FavoritesFollow,
}

/// Re-keys the favorites on a moved share: the volume id it had, and the volume it is now.
pub(crate) type FavoritesFollow = fn(&str, &FavoriteVolume);

/// What the network asks about this run of the app. Asked per call: the app knows some of it only
/// after it handed this over.
#[derive(Clone, Copy)]
pub struct ThisRun {
    /// Whether this is an E2E run, which must not look at the machine it runs on: not at the
    /// shares that were mounted before it, and not at the person's SSH config.
    pub is_e2e: fn() -> bool,
    /// Whether an update just now explains a dial this computer blocked (macOS's Local Network
    /// permission, still pinned to the binary the update replaced).
    pub update_explains_a_block: fn() -> bool,
    /// The share-list refusal a spec stubbed, answered instead of any host lookup or dial.
    #[cfg(feature = "playwright-e2e")]
    pub stubbed_share_list_refusal: fn() -> Option<cmdr_smb::ShareListError>,
}
