//! Whether two paths name the same item, the only way a volume can answer it.
//!
//! `dev+ino` doesn't exist out here, so identity is `Arc::ptr_eq` on the volume
//! plus a folded-leaf path comparison. It lives outside `conflict.rs` because
//! three callers that resolve no conflict at all ask it: `copy.rs` keeps
//! self-landing sources out of the bulk skip, `move_same.rs` drops them before
//! any engine runs, and `../../routing.rs` gives the pre-flight scan the answer
//! this engine will give.

use std::sync::Arc;

use super::super::super::state::WriteOperationState;
use super::super::super::types::WriteOperationError;
use super::super::dest_name_index::fold;
use super::super::volume_outage::through_outages;
use super::transfer_error::{PathRole, PathedVolumeError, WriteFailure};
use cmdr_fs::app_path::{AppName, AppPath, AppPathBuf, PathArithmetic};
use cmdr_fs::volume::{Volume, VolumeError};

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

/// One volume, two paths, one item?
#[cfg(test)]
#[path = "conflict_same_item_tests.rs"]
mod same_item_tests;
