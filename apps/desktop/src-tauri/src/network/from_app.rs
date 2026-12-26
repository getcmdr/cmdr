//! What the network needs of the app around it, in one value.
//!
//! ❗ For the border: what the app calls takes this when it uses most of it. Inside, a function
//! takes the fields it uses (`&VolumeManager`, `&LiveVolumes`, `&dyn SecretStore`, the folder),
//! ❌ never the whole value for one of them.

use std::path::PathBuf;
use std::sync::Arc;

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
}
