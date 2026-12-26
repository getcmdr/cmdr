//! The volume registry, and who hears when a volume in it changes: what every connect,
//! disconnect, and edit of a server's place needs together.

use std::sync::Arc;

use cmdr_fs::volume::{ConnectionState, VolumeId};
use cmdr_volumes::VolumeManager;

/// The registry the network's volumes live in, with who hears of a change to it. Cheap to
/// clone, so a background task takes its own.
#[derive(Clone)]
pub struct LiveVolumes {
    /// Which volumes there are.
    pub registry: &'static VolumeManager,
    /// Who hears that one came, went, or changed.
    pub news: Arc<dyn VolumeNews>,
}

/// Where news about volumes goes, one method per kind. Called from any thread, one with no
/// runtime included.
pub trait VolumeNews: Send + Sync {
    /// The volume list, or a fact one of its rows shows, changed. Debounced: ask as often as
    /// it's true.
    fn volumes_changed(&self);
    /// The volume `volume_id`, rooted at `volume_path`, is gone on purpose, so a pane on it
    /// goes home. Not debounced.
    fn volume_gone(&self, volume_id: &str, volume_path: &str);
    /// An edit moved a connected place's root or where it lands.
    fn root_edited(&self, edited: EditedRoot);
    /// A saved share mounted at its server's new address.
    fn share_moved(&self, moved: MovedShare);
    /// Another backend serves `volume_id` now, so the folders open on it re-read through that
    /// one, in its spelling.
    fn backend_replaced(&self, volume_id: &VolumeId);
}

/// A connected place whose root, start folder, or both an edit moved. Every path is an app path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditedRoot {
    /// The place's volume id, which an edit never changes.
    pub volume_id: String,
    /// The root it had until this edit.
    pub old_root: String,
    /// The root it has now.
    pub new_root: String,
    /// Where opening it landed until this edit.
    pub old_landing: String,
    /// Where it lands now.
    pub new_landing: String,
}

/// A saved share at its first mount at the new address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MovedShare {
    /// The id it had, which tabs still name.
    pub old_volume_id: String,
    /// The id the mount reported.
    pub new_volume_id: String,
    /// The prefix its paths carried until the move.
    pub old_prefix: String,
    /// Where it's mounted now: its new root, prefix, and landing.
    pub new_mount_path: String,
    /// What it's called.
    pub name: String,
    /// How live it is at its new id.
    pub connection_state: ConnectionState,
}
