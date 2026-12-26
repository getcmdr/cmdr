//! One share at several mount roots: another instance over the same session, and where each
//! known root sits inside the share. `DETAILS.md` § "Re-rooting a share".

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use cmdr_fs::ignore_poison::RwLockIgnorePoison;
use cmdr_fs::log_private::LogPrivate;

use super::{MountAnchor, MountRoot, SmbVolume};

impl SmbVolume {
    /// Another instance of this SAME share, addressing `new_root`.
    ///
    /// The registry's promotion path (`crates/cmdr-volumes/src/registry/roots.rs`), through
    /// [`Volume::rerooted`](cmdr_fs::volume::Volume::rerooted). Everything live is shared,
    /// so this is one allocation
    /// and no I/O; the share-scoped watcher is re-pointed at the new root so its
    /// listing-cache notifications keep landing where the panes are.
    ///
    /// An unrecorded `new_root` is treated as another mount of the SHARE ROOT,
    /// which is what every ordinary mount is and what this method assumed before
    /// anchored mounts existed at all (`/Volumes/testshare-1` beside `/Volumes/testshare`).
    /// Roots reach the registry from more places than the SMB upgrade path (the
    /// FSEvents watcher registers a fallback volume too), so refusing an
    /// unrecorded one would strand a share on a dead mount for the common case.
    ///
    /// An ANCHORED instance can't make that assumption: its paths carry an anchor,
    /// and applying it to a root that may not share one addresses a real path on
    /// the share nobody asked for. That case returns `None`, which the registry
    /// reads as `BackendCantReroot` and leaves the volume where it is — still
    /// browsable over smb2, just no longer claiming its paths are OS-openable.
    pub(super) fn instance_at_root(&self, new_root: &Path) -> Option<Self> {
        let promoted = self.sibling_at(new_root)?;
        *self.inner.active_mount_path.write_ignore_poison() = new_root.to_path_buf();
        Some(promoted)
    }

    /// The instance [`Self::instance_at_root`] hands out, with nothing of the share's moved.
    pub(super) fn sibling_at(&self, new_root: &Path) -> Option<Self> {
        let share_root = match self.inner.share_root_for(new_root) {
            Some(known) => known,
            None if self.share_root.is_empty() => String::new(),
            None => {
                log::warn!(
                    target: "smb_reroot",
                    "{}: not promoting to {} — this mount sits at '{}' inside the share and nothing recorded where that root sits",
                    LogPrivate::volume(&self.inner.share_name),
                    LogPrivate::dir_path(new_root),
                    LogPrivate::dir_path(&self.share_root)
                );
                return None;
            }
        };
        Some(Self {
            name: self.name.clone(),
            mount_path: MountRoot::new(new_root.to_path_buf()),
            share_root,
            mount_root_gone: AtomicBool::new(false),
            beside_the_active_root: false,
            inner: Arc::clone(&self.inner),
        })
    }

    /// Records a mount root this share is also reachable at, and where that root
    /// sits inside the share, so a later promotion
    /// ([`instance_at_root`](Self::instance_at_root)) can look the anchor up
    /// instead of assuming the one it already has.
    pub(crate) fn note_mount_root(&self, anchor: MountAnchor) {
        self.inner
            .share_root_by_mount
            .write_ignore_poison()
            .insert(anchor.mount_path, anchor.share_root);
    }

    /// Trades known mount roots with another instance of the SAME share, so
    /// whichever one the registry keeps knows where every root sits inside it.
    ///
    /// `self` takes over every root `other` was told about, and `other` learns
    /// where `self`'s own root sits. Both directions matter because which instance
    /// survives is the registry's call: a re-connect builds a whole new instance
    /// that needs its predecessor's roots, while a registry that keeps the
    /// incumbent needs the root the newcomer just brought. Doing both is cheaper
    /// than deciding, and idempotent.
    ///
    /// Existing entries win on the way in: a root this instance already knows was
    /// proven by this instance, so a stale anchor for it can't overwrite one.
    /// Without the exchange, either side could be asked to promote to a root only
    /// the other was told about, and would have to refuse a perfectly good one.
    pub fn exchange_mount_roots_with(&self, other: &Self) {
        let inherited = other.inner.share_root_by_mount.read_ignore_poison().clone();
        {
            let mut mine = self.inner.share_root_by_mount.write_ignore_poison();
            for (mount_path, share_root) in inherited {
                mine.entry(mount_path).or_insert(share_root);
            }
        }
        other.note_mount_root(MountAnchor {
            mount_path: self.mount_path.clone().into_path_buf(),
            share_root: self.share_root.clone(),
        });
    }
}
