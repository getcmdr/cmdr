//! Which volume serves an id or a path: the host's volume registry, as the
//! engine asks it.
//!
//! The engine never holds a registry of its own. It asks per call, by id, and
//! the host answers from whatever it keeps (Cmdr's is the `VolumeManager`,
//! through `host_wiring::operations::volumes`). The same answer serves the rollback
//! planner, whose [`VolumeLookup`] is this trait's supertrait.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use cmdr_fs::app_path::AppPath;
use cmdr_fs::volume::app_paths::RootMove;
use cmdr_fs::volume::{FolderRoutes, ResolvedVolume, Volume, VolumeId, root_volume_id_ref};
use cmdr_operation_log::rollback::VolumeLookup;

use crate::types::LinkDoubt;

/// An answer that needs I/O to give, as the `Volume` trait spells one.
pub type VolumeAnswer<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// The registry questions the engine asks. [`VolumeLookup::get`] is the plain
/// by-id lookup.
///
/// ❗ **A site passing a path calls [`resolve`](Self::resolve), never `get`.**
/// `resolve` routes a `.zip`-crossing or `.git/<category>/` path to the
/// read-only volume that serves it; `get` hands back the drive underneath. A
/// site that stays on `get` with a path in hand says why in one line.
pub trait OperationVolumes: VolumeLookup {
    /// The volume that serves `path` on `volume_id`, routed through an archive
    /// or the git portal where the path crosses one. The path comes back
    /// unchanged.
    fn resolve<'a>(&'a self, volume_id: &'a VolumeId, path: &'a AppPath) -> VolumeAnswer<'a, ResolvedVolume>;

    /// [`resolve`](Self::resolve) for a FOLDER something lands in (a transfer's
    /// destination): the one place an archive inside an archive is entered rather
    /// than acted on as a file, so a paste into one meets its read-only route,
    /// ❌ never the outer archive's edit driver. Default: `resolve`, for a host
    /// with no nested archives.
    fn resolve_folder<'a>(&'a self, volume_id: &'a VolumeId, path: &'a AppPath) -> VolumeAnswer<'a, ResolvedVolume> {
        self.resolve(volume_id, path)
    }

    /// Whether `path` could be served by a route rather than by the volume that
    /// holds it. Pure string work, the cheap gate in front of an awaited
    /// [`resolve`](Self::resolve): ❌ never the answer itself.
    fn routes_over_its_parent(&self, path: &AppPath) -> bool;

    /// [`routes_over_its_parent`](Self::routes_over_its_parent) for every canonical path right in
    /// `folder` (canonical too), so a long selection is asked about once per folder. ❗ It
    /// promises the SAME answer, name by name: [`FolderRoutes::AskEach`], the default, wherever
    /// the folder can't. Pure string work as well.
    fn routes_in_folder(&self, _folder: &AppPath) -> FolderRoutes {
        FolderRoutes::AskEach
    }

    /// Whether `path` lies INSIDE a confirmed archive on `volume_id` (the `.zip`
    /// file itself doesn't), confirmed through the parent's own I/O.
    fn path_is_inside_archive<'a>(&'a self, volume_id: &'a VolumeId, path: &'a AppPath) -> VolumeAnswer<'a, bool>;

    /// Whether `path` crosses into a confirmed archive on `volume_id`: the `.zip`
    /// file itself, or anything inside it.
    fn path_crosses_archive_boundary<'a>(
        &'a self,
        volume_id: &'a VolumeId,
        path: &'a AppPath,
    ) -> VolumeAnswer<'a, bool>;

    /// Where the paths of a share reached at several roots under one id go (Windows: `Z:/` and
    /// `//server/share/`): its active root, and its others. Every write start takes its paths
    /// there first (`serving_root.rs`). `None`, the default, for any other volume.
    fn share_root_move(&self, _volume_id: &VolumeId) -> Option<RootMove> {
        None
    }

    /// The registered volume one of whose mount roots is `root`, with its id.
    fn find_by_root(&self, root: &AppPath) -> Option<(VolumeId, Arc<dyn Volume>)>;

    /// Drops the parsed index of the archive at `archive_path`, so the next read
    /// sees an edit the engine just committed.
    fn forget_archive_index(&self, archive_path: &AppPath);

    /// Tells `listener`, by id, whenever a volume becomes available: it
    /// registers, or a registered volume reconnects in place (its session came
    /// back, which no registration announces).
    ///
    /// ❗ The listener runs INSIDE the registration or the backend's report of
    /// the reconnect: it returns at once and hands real work to a task.
    fn on_volume_arrival(&self, listener: Box<dyn Fn(&VolumeId) + Send + Sync>);

    /// Tells `listener` whenever a pane starts listing a folder: the volume's
    /// id and the folder, as the pane addressed it. The ledger settles the
    /// originals set aside, and edits landing, waiting there (`in_flight_listeners.rs`). A host without
    /// panes never calls it.
    ///
    /// ❗ The listener runs INSIDE the listing's start: it returns at once and
    /// hands real work to a task.
    #[allow(
        clippy::type_complexity,
        reason = "the same boxed-listener shape as `on_volume_arrival`, one arg wider; a public alias would widen the crate surface for one seam"
    )]
    fn on_folder_listed(&self, _listener: Box<dyn Fn(&VolumeId, &AppPath) + Send + Sync>) {}

    /// Why nothing is registered under `volume_id`. Ask it only after a lookup
    /// came back empty: it doesn't consult the registry. ❗ Asking never dials.
    fn unregistered<'a>(&'a self, volume_id: &'a VolumeId) -> VolumeAnswer<'a, UnregisteredVolume>;

    /// Registers the volume `volume_id` names when nothing is registered under it and the host
    /// can tell from the id alone what it is: a cloud drive's folder that appeared while the app
    /// ran. Every start asks before it looks at anything (`../serving_root.rs`), so its checks run
    /// on the volume the write lands on. Changes nothing for an id it can't place, and is free for
    /// a registered one. ❗ It never dials.
    fn adopt_unregistered<'a>(&'a self, _volume_id: &'a VolumeId) -> VolumeAnswer<'a, ()> {
        Box::pin(async {})
    }

    /// Whether an eject of `volume_id` is under way. An operation touching one
    /// waits in the queue until it isn't. ❗ Answered from memory, under the
    /// engine's admission lock.
    fn is_ejecting(&self, _volume_id: &VolumeId) -> bool {
        false
    }

    /// Tells `listener` whenever an eject ends, so an operation
    /// [`Self::is_ejecting`] held back starts. ❗ It runs inside the host's
    /// landing: no host lock may be held around it, since it runs an admission
    /// pass that asks [`Self::is_ejecting`] again. A host that never ejects
    /// keeps the default, which never calls it.
    fn on_eject_ended(&self, _listener: Box<dyn Fn() + Send + Sync>) {}

    /// The network share `path` sits on, by the volume id that serves it, whichever id the caller
    /// addressed it through; `None` for a local disk and anything else whose listings show their
    /// links. ❗ Answered from memory: a start asks it on every call.
    fn share_at(&self, _volume_id: &VolumeId, _path: &AppPath) -> Option<VolumeId> {
        None
    }

    /// The network share the OS mounted at or above `path`, whether or not a volume serves it here
    /// yet, by the id it would have, with the share's name. For a path off a mount that isn't a
    /// local disk and that [`share_at`](Self::share_at) doesn't know: it reads the mount table.
    fn mounted_share_at(&self, _path: &AppPath) -> Option<(VolumeId, String)> {
        None
    }

    /// Makes sure the direct connection serves the share `volume_id`, connecting now if it may
    /// and isn't up, so its links can be told from its folders (`../share_links.rs`). `Ok` means
    /// the id answers with that connection's volume from here on.
    ///
    /// ❗ A share the person switched off is refused, ❌ never dialed.
    ///
    /// # Errors
    ///
    /// Why nobody can tell.
    fn connect_share<'a>(&'a self, _volume_id: &'a VolumeId) -> VolumeAnswer<'a, Result<(), LinkDoubt>> {
        Box::pin(async { Err(LinkDoubt::NotReachable) })
    }

    /// [`connect_share`](Self::connect_share) before items go, or are replaced, that may be links
    /// themselves, which nobody is asked about: where `volume_id` is a share on the OS's mount, puts it on its direct
    /// connection if that's allowed and comes up soon, and changes nothing otherwise. Free for any
    /// other volume.
    ///
    /// ❗ A person is waiting for something as plain as deleting a file, so it gives up early, and
    /// at once where the connection didn't come up a moment ago.
    fn connect_share_soon<'a>(&'a self, _volume_id: &'a VolumeId) -> VolumeAnswer<'a, ()> {
        Box::pin(async {})
    }

    /// Opens the share `volume` served again, after the registry let it go because its mount
    /// went away ([`Volume::retirement`]). Asked on every reconnect tick of an operation that
    /// waits for it (`../transfer/volume_outage.rs`); the host decides everything else: whether
    /// the share went by itself, whether Cmdr may sign in, and whether it's the same share at the
    /// same place. The operation never carries on from this answer: only a successor in the
    /// registry lets it.
    ///
    /// ❗ Dropping the answer (a Cancel, the wait's deadline) calls the attempt off, and a mount
    /// that lands after that goes away again. ❗ No dialog may open from here.
    fn reopen_share<'a>(&'a self, _volume: &'a Arc<dyn Volume>) -> VolumeAnswer<'a, ShareReopening> {
        Box::pin(async { ShareReopening::StillOut })
    }

    /// Which volume id is this host's LOCAL DISK, the one the engine's `std::fs`
    /// bodies (the local copy, move, delete, and trash, the local rename and its
    /// `lstat` pre-flight) may run on: the desktop's is
    /// [`DEFAULT_VOLUME_ID`](cmdr_fs::volume::DEFAULT_VOLUME_ID), and a host with
    /// no local disk (the browser demo, whose one volume is also called `"root"`)
    /// answers `None`, so every operation takes the volume engine.
    fn local_disk_id(&self) -> Option<&VolumeId> {
        Some(root_volume_id_ref())
    }

    /// The local disk, when `volume_id` names it: the capability every local-disk
    /// branch of the engine needs to run, so the `std::fs` engine can't start on
    /// a volume that isn't one. ❌ Don't override it; answer [`Self::local_disk_id`].
    fn local_disk<'a>(&self, volume_id: &'a VolumeId) -> Option<LocalDisk<'a>> {
        (self.local_disk_id() == Some(volume_id)).then_some(LocalDisk { volume_id })
    }
}

/// Proof that an id is this host's local disk, handed out only by
/// [`OperationVolumes::local_disk`] (its field is private, so nothing else can make
/// one). The engine's local-disk branches take it, so "run the `std::fs` engine on
/// a volume that isn't the local disk" can't be written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalDisk<'a> {
    volume_id: &'a VolumeId,
}

impl<'a> LocalDisk<'a> {
    /// The local disk's volume id.
    pub fn volume_id(&self) -> &'a VolumeId {
        self.volume_id
    }
}

/// What asking for a share to be opened again came to ([`OperationVolumes::reopen_share`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShareReopening {
    /// Not back yet, or no share at all: ask again later.
    StillOut,
    /// It's mounted where it was, and served again.
    Opened,
    /// Cmdr doesn't open this one itself, so the wait says that a person can.
    UpToPerson,
}

/// Why no volume is registered under an id. Each caller maps it into its own
/// vocabulary: ❌ never word a not-connected id as a dropped session or a
/// deleted folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnregisteredVolume {
    /// A listed device or a saved server that nothing has connected yet.
    NotConnected,
    /// An id nothing lists or saves: a volume that left the registry.
    Gone,
}

/// The answer for a host with no volumes: a bench, a tool, an engine before the
/// app wired its own. Nothing is registered, every id is gone, and a listener is
/// never called.
#[cfg(any(test, feature = "testing"))]
pub(super) struct NoOperationVolumes;

#[cfg(any(test, feature = "testing"))]
impl VolumeLookup for NoOperationVolumes {
    fn get(&self, _volume_id: &VolumeId) -> Option<Arc<dyn Volume>> {
        None
    }
}

#[cfg(any(test, feature = "testing"))]
impl OperationVolumes for NoOperationVolumes {
    fn resolve<'a>(&'a self, _id: &'a VolumeId, path: &'a AppPath) -> VolumeAnswer<'a, ResolvedVolume> {
        Box::pin(async move { ResolvedVolume::passthrough_at(None, path) })
    }

    fn routes_over_its_parent(&self, _path: &AppPath) -> bool {
        false
    }

    fn path_is_inside_archive<'a>(&'a self, _id: &'a VolumeId, _path: &'a AppPath) -> VolumeAnswer<'a, bool> {
        Box::pin(async { false })
    }

    fn path_crosses_archive_boundary<'a>(&'a self, _id: &'a VolumeId, _path: &'a AppPath) -> VolumeAnswer<'a, bool> {
        Box::pin(async { false })
    }

    fn find_by_root(&self, _root: &AppPath) -> Option<(VolumeId, Arc<dyn Volume>)> {
        None
    }

    fn forget_archive_index(&self, _archive_path: &AppPath) {}

    fn on_volume_arrival(&self, _listener: Box<dyn Fn(&VolumeId) + Send + Sync>) {}

    fn unregistered<'a>(&'a self, _id: &'a VolumeId) -> VolumeAnswer<'a, UnregisteredVolume> {
        Box::pin(async { UnregisteredVolume::Gone })
    }
}
