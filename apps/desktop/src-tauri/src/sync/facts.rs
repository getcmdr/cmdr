//! What the guards and the run need to know about each side's volume and folder:
//! whether it takes writes, where its deletes go, whether its dates are upload
//! times, and which route serves it. Read when the review is asked for, so a share
//! that went read-only since the walk is caught.

use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::deadline::{Raced, race_detached};
use cmdr_fs::name_fold::fold_name;
use cmdr_fs::volume::{BackendKind, RoutedKind, Volume, VolumeId, WriteAccess};
use cmdr_sync::guards::{SideFacts, SyncRoute};

use super::wire::SyncDeleteVia;
use crate::settings::NoTrashTarget;

/// How long a review waits on a volume's write-access answer. Past it the side
/// counts as writable: the write engine asks again at the start and refuses a side
/// that isn't, so a slow answer costs a later refusal, never a write.
const WRITE_ACCESS_WAIT: Duration = Duration::from_secs(5);

/// A side as the session holds it: the volume serving the folder (a route's when
/// one serves it), the folder, and the route.
#[derive(Clone)]
pub(crate) struct Side {
    /// The volume id the frontend named.
    pub volume_id: VolumeId,
    /// The folder on it.
    pub root: AppPathBuf,
    /// The volume serving `root`: the drive, or the route's volume.
    pub volume: Arc<dyn Volume>,
    /// The route serving `root`, confirmed or not: a write must refuse either way.
    pub route: Option<RoutedKind>,
}

/// One side's facts for the guards, and how its deletes go. `other` is the other
/// side, for whether the two roots overlap.
pub(crate) async fn side_facts(side: &Side, other: &Side, no_trash: NoTrashTarget) -> (SideFacts, SyncDeleteVia) {
    let trash = has_os_trash(&*side.volume);
    let via = match (trash, no_trash) {
        (true, _) => SyncDeleteVia::Trash,
        (false, NoTrashTarget::DeletePermanently) => SyncDeleteVia::Permanent,
        (false, NoTrashTarget::KeepInDatedFolder) => SyncDeleteVia::KeepInDatedFolder,
    };
    let route = side.route.map(sync_route);
    let read_only = route.is_none() && unwritable(&side.volume, &side.root).await;
    let facts = SideFacts {
        read_only,
        // What the guards read as "a delete there can be taken back": the trash, or
        // the dated folder. Only a permanent delete earns the warning.
        has_trash: via != SyncDeleteVia::Permanent,
        dates_are_upload_times: side.volume.backend_kind() == BackendKind::S3,
        route,
        overlaps_other_root: roots_overlap(side, other),
    };
    (facts, via)
}

/// Whether one root is the other or holds it, on the same storage: the same
/// volume id, or two volumes on this machine's own file system (both have a
/// `local_path()`, so their paths share one namespace). Names compare folded
/// (`fold_name`: Unicode form and case), as a case-insensitive volume matches
/// them; on a case-sensitive one that refuses two folders that differ only in
/// case, the safe mistake. The write engine's start refuses by the same rule
/// (`crates/cmdr-operations`' `synchronize/start.rs`).
pub(crate) fn roots_overlap(left: &Side, right: &Side) -> bool {
    let same_storage = left.volume_id == right.volume_id
        || Arc::ptr_eq(&left.volume, &right.volume)
        || (left.volume.local_path().is_some() && right.volume.local_path().is_some());
    // As each volume's rows spell it: a phone's `/DCIM` and `mtp://…/DCIM` are one folder.
    let left_root = left.volume.listing_path(&left.root);
    let right_root = right.volume.listing_path(&right.root);
    same_storage
        && left_root.same_root(&right_root)
        && left_root
            .names()
            .zip(right_root.names())
            .all(|(a, b)| fold_name(a) == fold_name(b))
}

/// Whether the write engine's trash takes items on `volume`: the OS trash, which
/// only a volume with a local path has (the same rule the run's start refuses by).
pub(crate) fn has_os_trash(volume: &dyn Volume) -> bool {
    volume.has_trash() && volume.local_path().is_some()
}

/// A route, as the guards name it. An archive inside a snapshot or another archive is an archive.
fn sync_route(kind: RoutedKind) -> SyncRoute {
    match kind {
        RoutedKind::Archive | RoutedKind::ArchiveInSnapshot | RoutedKind::NestedArchive => SyncRoute::Archive,
        RoutedKind::GitPortal => SyncRoute::Git,
        RoutedKind::Restic => SyncRoute::Restic,
    }
}

/// The volume says nothing can land in `root`. A slow or unknown answer is not
/// "read-only": the engine asks again at the start.
async fn unwritable(volume: &Arc<dyn Volume>, root: &AppPathBuf) -> bool {
    let volume = Arc::clone(volume);
    let root = root.clone();
    let asked = race_detached(WRITE_ACCESS_WAIT, async move { volume.write_access_at(&root).await }).await;
    matches!(asked, Raced::Answered(Ok(WriteAccess::Unwritable { .. })))
}
