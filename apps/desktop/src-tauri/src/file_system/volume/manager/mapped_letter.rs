//! A share Windows reaches at a mapped drive letter (`Z:/`) and at its UNC root
//! (`//server/share/`), both under one id: which root serves, and a path spelled at the other.
//!
//! A mapped letter serves whichever root registered first (#1905): the switcher's row, the pane,
//! and the eject all stand on the letter, so a share that outlived its letter on its UNC root has
//! to move back when it's mapped again. Every rule here asks for a drive or UNC root of an SMB
//! share, which no macOS or Linux mount has, so theirs keep the root registered first.
//! `../DETAILS.md` § "A mapped letter serves its share".

use super::roots::{Registration, mount_root_from_os};
use super::{Volume, VolumeManager};
use crate::ignore_poison::RwLockIgnorePoison;
use cmdr_fs::app_path::AppPath;
use cmdr_fs::volume::windows_volume_ids::{is_letter_root, is_mapped_share_root};
use cmdr_fs::volume::{VolumeId, VolumeScheme};
use std::path::Path;
use std::sync::Arc;

/// Whether a share's root `incoming` takes over from its active root `active`: a mapped letter
/// over the UNC root, and of two letters the first by name, the drive table's own pick for the
/// row (`windows_volume_ids::with_aliases`). ❌ Not for a disk: two letters claiming one local id
/// may be two disks.
pub(super) fn letter_takes_over(id: &VolumeId, active: &AppPath, incoming: &AppPath) -> bool {
    let (active, incoming) = (active.wire(), incoming.wire());
    if VolumeScheme::of(id.as_str()) != VolumeScheme::Smb || !is_letter_root(&incoming) {
        return false;
    }
    // By the roots' text: a POSIX host's tests read a `//` root as a POSIX path.
    active.starts_with("//") || (is_letter_root(&active) && incoming.to_lowercase() < active.to_lowercase())
}

/// Whether both roots are ones Windows reaches the share `id` at.
pub(super) fn are_one_share(id: &VolumeId, a: &AppPath, b: &AppPath) -> bool {
    VolumeScheme::of(id.as_str()) == VolumeScheme::Smb
        && is_mapped_share_root(&a.wire())
        && is_mapped_share_root(&b.wire())
}

impl Registration {
    /// Records the root `root` that just arrived for `id`, moving the live volume to it when
    /// it's the letter that takes over. The volume keeps its session: this is a promotion
    /// (`Volume::rerooted`), and a backend that declines one stays where it is.
    pub(super) fn record_arrived_root(&mut self, id: &VolumeId, root: &AppPath) {
        self.record_root(root);
        if letter_takes_over(id, self.volume.root(), root)
            && let Some(moved) = self.volume.rerooted(root)
        {
            self.volume = moved;
            self.mark_live(root);
        }
    }
}

impl VolumeManager {
    /// Notes that the share `id` was mapped to the letter root `root` a moment ago, so the letter
    /// serves before the drive watcher hears of it. Does nothing for any other root, and for an
    /// id nothing registered. `root` is the native mount path, as [`Self::find_by_root`]'s.
    pub fn note_mapped_letter(&self, id: &VolumeId, root: &Path) {
        let Some(root) = mount_root_from_os(root) else {
            return;
        };
        let mut volumes = self.volumes.write_ignore_poison();
        if let Some(entry) = volumes.get_mut(id)
            && letter_takes_over(id, entry.volume.root(), &root)
        {
            entry.record_arrived_root(id, &root);
        }
    }

    /// [`get`](Self::get) for a caller holding `path`: the volume at the root `path` is spelled
    /// at, when that's another drive or UNC root of the same mapped share. Any other path gets
    /// the volume at its active root.
    pub(super) fn get_at(&self, volume_id: &str, path: &AppPath) -> Option<Arc<dyn Volume>> {
        let volumes = self.volumes.read_ignore_poison();
        let entry = volumes.get(volume_id)?;
        let at_another_root = entry.roots.len() > 1
            && VolumeScheme::of(volume_id) == VolumeScheme::Smb
            && entry.roots.iter().any(|root| is_letter_root(&root.path.wire()))
            && !path.is_on_volume(entry.volume.root());
        let elsewhere = at_another_root
            .then(|| entry.roots.iter().find(|root| path.is_on_volume(&root.path)))
            .flatten()
            .and_then(|root| entry.volume.addressed_at(&root.path));
        Some(elsewhere.unwrap_or_else(|| Arc::clone(&entry.volume)))
    }
}
