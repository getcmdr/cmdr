//! What the symlinks that face each other hold, read once both trees are whole: a copied link has
//! a date of its own, so only its target says that two are the same (`DETAILS.md` § "The walk").

use std::ffi::OsString;
use std::sync::Arc;
use std::sync::atomic::AtomicU64;

use cmdr_fs::app_path::{AppPathBuf, RelativeAppPath};
use cmdr_fs::log_error::LogError;
use cmdr_fs::volume::{Volume, VolumeError};
use futures_util::stream::{FuturesUnordered, StreamExt as _};

use super::{Reads, WalkError, finish_unless_stalled, listing_slots};
use crate::classify::link_pairs;
use crate::model::{CompareOptions, NodeId, SyncTree, rel_path};

/// One side as the walk was given it: the volume, and the root folder on it.
pub(super) type Side = (Arc<dyn Volume>, AppPathBuf);

/// Notes in both trees what each pair of links holds. A target that can't be read stays unknown,
/// and its pair compares by date and size.
pub(super) async fn read_facing(
    (left, right): (&Side, &Side),
    trees: &mut (SyncTree, SyncTree),
    options: &CompareOptions,
    reads: &Reads<'_>,
) -> Result<(), WalkError> {
    if !says_targets(&*left.0) || !says_targets(&*right.0) {
        return Ok(());
    }
    let (left_ids, right_ids): (Vec<_>, Vec<_>) = link_pairs(&trees.0, &trees.1, options).into_iter().unzip();
    let (left_targets, right_targets) = futures_util::future::try_join(
        read_side(left, &trees.0, left_ids, reads),
        read_side(right, &trees.1, right_ids, reads),
    )
    .await?;
    for (tree, targets) in [(&mut trees.0, left_targets), (&mut trees.1, right_targets)] {
        for (id, target) in targets {
            tree.note_link_target(id, target);
        }
    }
    Ok(())
}

/// An archive may hold a target in its packed data, where each one costs a decode of what's before
/// it: a comparison doesn't ask.
fn says_targets(volume: &dyn Volume) -> bool {
    !volume.links_land_last()
}

/// The targets of `ids`, as many as the volume gives. Each read is a task of its own, as a listing
/// is; the first one to go silent, a connection that's gone, or a volume that reads no targets ends
/// the asking.
async fn read_side(
    (volume, root): &Side,
    tree: &SyncTree,
    ids: Vec<NodeId>,
    reads: &Reads<'_>,
) -> Result<Vec<(NodeId, OsString)>, WalkError> {
    let mut targets = Vec::with_capacity(ids.len());
    let mut ids = ids.into_iter();
    let mut in_flight = FuturesUnordered::new();
    loop {
        while in_flight.len() < listing_slots(&**volume)
            && let Some(id) = ids.next()
        {
            let path = rel_path(tree, id).and_then(|rel| root.join_relative(RelativeAppPath::new(&rel).ok()?).ok());
            let Some(path) = path else { continue };
            let volume = Arc::clone(volume);
            let read = reads.runtime.spawn(async move { volume.read_link_target(&path).await });
            in_flight.push(async move {
                let no_ticks = AtomicU64::new(0);
                (id, finish_unless_stalled(read, &no_ticks, reads.stall_limit).await)
            });
        }
        let read = tokio::select! {
            biased;
            () = reads.cancel.cancelled() => return Err(WalkError::Cancelled),
            read = in_flight.next() => read,
        };
        match read {
            Some((id, Some(Ok(Ok(Some(target)))))) => targets.push((id, target.into_os_string())),
            // Changed since the listing, or its task ended early.
            Some((_, Some(Ok(Ok(None)) | Err(_)))) => {}
            Some((_, Some(Ok(Err(VolumeError::NotSupported))) | None)) | None => return Ok(targets),
            // The connection is gone or gave up: every further one would wait as long.
            Some((_, Some(Ok(Err(error))))) if error.transport_fault().is_some() => {
                log::debug!("sync walk: no more link targets: {}", LogError(&error));
                return Ok(targets);
            }
            Some((_, Some(Ok(Err(error))))) => {
                log::debug!("sync walk: can't read what a link holds: {}", LogError(&error));
            }
        }
    }
}
