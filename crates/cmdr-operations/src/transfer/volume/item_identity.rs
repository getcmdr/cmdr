//! Whether two paths name the same item, the only way a volume can answer it.
//!
//! `dev+ino` doesn't exist out here, so identity is `Arc::ptr_eq` on the volume
//! plus a folded-leaf path comparison. It lives outside `conflict.rs` because
//! three callers that resolve no conflict at all ask it: `copy.rs` keeps
//! self-landing sources out of the bulk skip, `move_same.rs` drops them before
//! any engine runs, and `../../routing.rs` gives the pre-flight scan the answer
//! this engine will give.

use super::super::super::endings::LeftOut;
use std::sync::Arc;

use super::super::super::conflict::may_replace;
use super::super::super::picked_items::Pair;
use super::super::super::state::WriteOperationState;
use super::super::super::types::{ConflictResolution, WriteOperationError};
use super::super::dest_name_index::fold;
use super::super::volume_outage::through_outages;
use super::transfer_error::{PathRole, PathedVolumeError, WriteFailure};
use cmdr_fs::app_path::{AppName, AppPath, AppPathBuf, PathArithmetic};
use cmdr_fs::volume::{Volume, VolumeError};
use cmdr_operation_log::types::SkipReason;

/// Whether `source_path` and `dest_path` name the same item: the question
/// `validation::lands_on_itself` settles with `dev+ino` on the local-FS side, asked
/// the only way a volume can answer it.
///
/// Same volume is `Arc::ptr_eq`, which is what every path in this directory
/// already means by it (the dest-inside-source guard included): the command
/// layer hands one `Arc` for a same-volume-id transfer.
///
/// `copy.rs` asks it too, to keep the sources it covers out of the pre-known-conflict
/// bulk skip, and `routing::landings_on_a_source` gives its batch answer by
/// `same_item_key`, the pre-flight conflict scan's answer this engine will give.
pub(crate) fn is_the_same_item(
    source_volume: &Arc<dyn Volume>,
    source_path: &AppPath,
    dest_volume: &Arc<dyn Volume>,
    dest_path: &AppPath,
) -> bool {
    Arc::ptr_eq(source_volume, dest_volume) && is_the_same_volume_path(source_path, dest_path)
}

/// Whether two paths on ONE volume name the same item: the SAME parent
/// directory, and a final component the destination's backend would resolve onto
/// one entry.
///
/// The leaf is compared folded (NFC + lowercase), the key `DestNameIndex` buckets
/// destination names under, so a case-differing route (SMB shares, macOS
/// volumes) or an NFC/NFD-differing one (macOS and SMB move paths between the two
/// routinely) counts. That fold answers exactly one question — "would this
/// backend treat these two NAMES as the same, in one listing" — and the leaf is
/// the only component we ever have a listing for.
///
/// ❌ The parents are NOT folded. Whether `/DCIM` and `/dcim` are one directory
/// is the backend's call, and a case-sensitive one (MTP is; an SMB share can be)
/// says no, so folding them turns a genuine cross-folder transfer into a
/// self-collision: the move writes nothing, reports `Done`, and the user is told
/// an item moved that didn't. Being wrong the other way costs the ordinary
/// conflict path on a case-insensitive backend reached by a differently-cased
/// route, which is where such a transfer landed before this rule existed.
///
/// A non-UTF-8 leaf can't be folded the way a backend would, so there only a
/// byte-exact match counts — the same stance `DestNameIndex::lookup` takes.
///
/// The same-volume move drops its self-colliding sources with this before any
/// engine runs (`move_same.rs`), which is why it isn't private to the resolver.
///
/// Split by the app path, so on Windows a POSIX server's `a\b.txt` is one name in
/// its folder, ❌ never `b.txt` in `a` (#1491: a move to a chosen `a\b.txt` read
/// `/dst/a/b.txt` as already in place). Each leaf is folded as the native text it
/// spells (`native_text`), so a literal escape-range code point folds as it did.
pub(crate) fn is_the_same_volume_path(source_path: &AppPath, dest_path: &AppPath) -> bool {
    same_item_key(source_path) == same_item_key(dest_path)
}

/// The key [`is_the_same_volume_path`] compares, so a batch asks it by hashing instead of
/// pairing: two paths name one item exactly when their keys are equal. The parent stays
/// unfolded and a leaf with no native text compares byte-exact, as there.
#[derive(Debug, PartialEq, Eq, Hash)]
pub(crate) enum SameItemKey {
    /// The parent and the folded leaf.
    Folded(Option<AppPathBuf>, String),
    /// A path whose leaf can't be folded (or that has none): itself.
    Exact(AppPathBuf),
}

/// `path`'s [`SameItemKey`].
pub(crate) fn same_item_key(path: &AppPath) -> SameItemKey {
    match path.file_name().and_then(AppName::native_text) {
        Some(leaf) => SameItemKey::Folded(path.parent().map(AppPath::to_owned), fold(&leaf)),
        None => SameItemKey::Exact(path.to_owned()),
    }
}

/// Whether `source` already sits at `lands`, on the one volume a move stays inside, so there's
/// nothing to move.
///
/// ❗ A rename that only changes the case (`Photos → photos`) is that on most volumes, and a real
/// one on an object store, whose names are exact: there the store is asked, and `photos` missing
/// (or listed beside `Photos`) means the two are different items. Read as "already there", the
/// rename reported itself done and changed nothing.
pub(super) async fn is_already_at(
    state: &Arc<WriteOperationState>,
    volume: &Arc<dyn Volume>,
    source: &AppPath,
    lands: &AppPath,
) -> Result<bool, WriteOperationError> {
    if !is_the_same_volume_path(source, lands) {
        return Ok(false);
    }
    if source == lands || state.target_names.chosen_for(source).is_none() || !volume.renames_can_copy() {
        return Ok(true);
    }
    let (Some(folder), Some(name)) = (lands.parent(), lands.file_name()) else {
        return Ok(true);
    };
    through_outages(state, &[volume], || async {
        let failed = |e| PathedVolumeError::new(PathRole::Destination, lands, e);
        match volume.get_metadata(lands).await {
            Err(VolumeError::NotFound(_)) => Ok(false),
            Err(e) => Err(failed(e)),
            // A store that keeps its keys on a disk that folds case answers with the source.
            Ok(_) => {
                let listed = volume.list_directory(folder, None).await.map_err(failed)?;
                Ok(!listed.iter().any(|entry| *entry.name == *name))
            }
        }
    })
    .await
    .map_err(|failure| WriteFailure::from(failure).error)
}

/// Whether `resolution` may end with a picked item replaced (`../../picked_items.rs`): the entry at
/// `dest` by `source`, which only one volume on both sides can bring about.
async fn spares_a_picked_item(
    state: &Arc<WriteOperationState>,
    resolution: ConflictResolution,
    (source_volume, incoming): (&Arc<dyn Volume>, &AppPath),
    (volume, place): (&Arc<dyn Volume>, &AppPath),
) -> Result<bool, PathedVolumeError> {
    if !may_replace(resolution) || !Arc::ptr_eq(source_volume, volume) {
        return Ok(false);
    }
    for pair in state.picked.matches_on_volume(place, incoming) {
        if are_one_entry(state, volume, &pair).await? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Whether the entry at `dest` is one this run placed ([`is_own_landing`]) or carries
/// ([`spares_a_picked_item`]), so `source` may not replace it: the reason it then stays for.
pub(super) async fn is_this_runs_own(
    state: &Arc<WriteOperationState>,
    resolution: ConflictResolution,
    source: (&Arc<dyn Volume>, &AppPath),
    dest: (&Arc<dyn Volume>, &AppPath),
) -> Result<Option<LeftOut>, PathedVolumeError> {
    if is_own_landing(state, dest.0, dest.1).await? {
        return Ok(Some(LeftOut::AlreadyThere));
    }
    let spares = spares_a_picked_item(state, resolution, source, dest).await?;
    Ok(spares.then_some(LeftOut::Because(SkipReason::AlsoPicked)))
}

/// Whether this operation placed the entry at `dest` itself, or a folder above it, in whatever
/// spelling (`../../placed_entries.rs`).
async fn is_own_landing(
    state: &Arc<WriteOperationState>,
    volume: &Arc<dyn Volume>,
    dest: &AppPath,
) -> Result<bool, PathedVolumeError> {
    for pair in state.placed.matches_on_volume(dest) {
        if are_one_entry(state, volume, &pair).await? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Whether the two spellings of `pair` are one entry on `volume`. A drive that ignores case, or a
/// Unicode form, has one entry for both; one that tells them apart lists both, side by side, or
/// finds nothing under the picked item's own name once that moved on. So each folder on the way
/// where they part is listed. ❌ Never decided by [`is_the_same_volume_path`]'s fold alone: that
/// would skip a file the person did say to replace, on an exact store.
async fn are_one_entry(
    state: &Arc<WriteOperationState>,
    volume: &Arc<dyn Volume>,
    pair: &Pair<AppPathBuf>,
) -> Result<bool, PathedVolumeError> {
    let mut parted = Vec::new();
    let (mut picked, mut met) = (&*pair.picked, &*pair.met);
    while picked != met {
        let (Some(folder), Some(met_folder)) = (picked.parent(), met.parent()) else {
            return Ok(false);
        };
        if picked.file_name() != met.file_name() {
            parted.push((folder, picked, met.file_name()));
        }
        (picked, met) = (folder, met_folder);
    }
    // Outermost first: a folder below is asked by the picked item's spelling, the same folder by then.
    for (folder, picked, met_name) in parted.into_iter().rev() {
        let asked = through_outages(state, &[volume], || async {
            let one = one_entry_in(volume, folder, picked, met_name).await;
            one.map_err(|e| PathedVolumeError::new(PathRole::Destination, picked, e))
        })
        .await;
        match asked {
            Ok(true) => {}
            Ok(false) => return Ok(false),
            Err(e) if matches!(e.error, VolumeError::NotFound(_)) => return Ok(false),
            Err(e) => return Err(e),
        }
    }
    Ok(true)
}

/// [`are_one_entry`] for one folder: whether `met_name` there is the entry at `picked`, whose name is
/// spelled another way. `NotFound` when nothing answers to `picked`.
async fn one_entry_in(
    volume: &Arc<dyn Volume>,
    folder: &AppPath,
    picked: &AppPath,
    met_name: Option<&AppName>,
) -> Result<bool, VolumeError> {
    let listed = volume.list_directory(folder, None).await?;
    let lists = |name: Option<&AppName>| listed.iter().any(|entry| Some(&*entry.name) == name);
    if lists(picked.file_name()) {
        return Ok(!lists(met_name));
    }
    // It moved on, or it was picked under a spelling the volume takes and doesn't list.
    volume.entry_kind(picked).await.map(|_| true)
}

/// One volume, two paths, one item?
#[cfg(test)]
#[path = "conflict_same_item_tests.rs"]
mod same_item_tests;
