//! What a route asks about where a transfer's items land, before it starts: the folder as its
//! engine takes it, whether the chosen names hold there, and which of them are the source itself.

use std::path::PathBuf;
use std::sync::Arc;

use super::destination::{no_such_destination, resolve_dest_path};
use crate::leaf_validation::{validate_transfer_leaves, validate_transfer_leaves_at};
use crate::transfer::volume::{native_roots, on_local_root, same_item_key};
use crate::types::WriteOperationError;
use crate::validation;
use crate::wire_paths::{start_native, start_native_on, start_natives};
use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::volume::Volume;

/// The folder a transfer's sources land in, as its engine takes it: a zip's
/// inner path as anchored on its drive (the archive driver splits it at the
/// boundary), any other destination anchored again on the volume that serves it
/// ([`resolve_dest_path`], idempotent). The routed start validates the leaves
/// against this, once. Crosses into the engine's `std::path` bodies here.
pub(crate) fn landing_parent(
    dest_volume: &Arc<dyn Volume>,
    dest_path: &AppPath,
    into_zip: bool,
) -> Result<AppPathBuf, WriteOperationError> {
    if into_zip {
        return Ok(dest_path.to_owned());
    }
    resolve_dest_path(dest_volume, &dest_path.wire()).map_err(|_| no_such_destination(&dest_path.wire()))
}

/// The routed start's one check of a transfer's leaves
/// (`leaf_validation::validate_transfer_leaves`), in the frame the engine that runs
/// will walk. A both-local transfer runs on the native engines over re-rooted
/// paths (`transfer::volume::on_local_root`), so its leaves are re-keyed the
/// same way and checked by `dev+ino` as well as by name, in the native engines' `std::path` values
/// (`wire_paths::start_native`, crossed here, where only a both-local route needs them); anything else (a zip's inner path, a remote
/// volume) is checked by name in the typed paths as given
/// (`leaf_validation::validate_transfer_leaves_at`).
pub(super) fn validate_leaves_for_route(
    leaves: &crate::types::TransferLeaves,
    source_volume: &Arc<dyn Volume>,
    source_paths: &[AppPathBuf],
    dest_volume: &Arc<dyn Volume>,
    dest_path: &AppPath,
    into_zip: bool,
) -> Result<(), WriteOperationError> {
    // Sources that keep their own names have nothing to check, and a both-local route would
    // convert every path to native text for it first (4.7 ms of a 10,000-file start).
    if leaves.names_nothing() {
        return Ok(());
    }
    let local_roots = native_roots(source_volume.as_ref(), dest_volume.as_ref());
    let (Some((src_root, _)), false) = (local_roots, into_zip) else {
        return validate_transfer_leaves_at(leaves, source_paths, dest_path);
    };
    let (native_sources, native_dest) = (
        start_natives(source_paths)?,
        start_native_on(dest_volume.as_ref(), dest_path)?,
    );
    let sources: Vec<PathBuf> = native_sources.iter().map(|p| on_local_root(&src_root, p)).collect();
    validate_transfer_leaves(
        &leaves.clone().rebased(|p| on_local_root(&src_root, p)),
        &sources,
        &native_dest,
    )
}

/// For each of `dest_paths`, whether transferring ANY of `source_paths` would land
/// on that very item, which both engines answer by duplicating rather than by
/// asking (`transfer/DETAILS.md` § "Self-collision (duplicating in place)").
///
/// The pre-flight conflict scan asks this AHEAD of the engines, so it has to
/// give the answer the engine that will actually run gives, and the two engines
/// answer identity differently. Same fork as `copy_between_volumes` makes: a
/// both-local transfer is handed to the local engine, whose rule is a proven
/// file id match (`validation::lands_on_itself`, which settles a symlinked parent
/// and a case- or NFC/NFD-differing route, and reports a pair it can't tell apart
/// as the clash the engine asks about); everything else stays on the cross-volume
/// engine, whose rule is one volume, the same parent, and a folded leaf
/// (`is_the_same_item`).
/// Answering it here rather than in each backend's `scan_for_conflicts` is what
/// keeps `SourceItemInfo` a name-and-size DTO with no source path in it.
///
/// ❗ Batched by hashing each side's identity once (`validation::proven_id`,
/// `same_item_key`), ❌ never by pairing: 20 clashes against a 200,000-file
/// selection paired took 19.5 s, and 100,000 clashes never finished. It reads no
/// source when no destination has an id, so a scan that found nothing pays nothing.
///
/// The local arm anchors both sides the way that fork does: `join` for the
/// source (an absolute clipboard path wins over the volume root) and
/// `root_anchored` for the destination (idempotent, so an already-absolute
/// listing path passes through). A path with no native spelling never reaches
/// the native engines (their start refuses it, `wire_paths::start_native`), so
/// nothing lands on or from it.
pub(crate) fn landings_on_a_source(
    source_volume: &Arc<dyn Volume>,
    source_paths: &[AppPathBuf],
    dest_volume: &Arc<dyn Volume>,
    dest_paths: &[&AppPath],
) -> Vec<bool> {
    use std::collections::HashSet;
    match native_roots(source_volume.as_ref(), dest_volume.as_ref()) {
        // Both local: the OS answers by `dev+ino`, on the paths the native engines walk.
        Some((source_root, _)) => {
            let dest_ids: Vec<_> = dest_paths
                .iter()
                .map(|dest| {
                    start_native_on(dest_volume.as_ref(), dest)
                        .ok()
                        .and_then(|dest| validation::proven_id(&dest))
                })
                .collect();
            if dest_ids.iter().all(Option::is_none) {
                return vec![false; dest_paths.len()];
            }
            let source_ids: HashSet<_> = source_paths
                .iter()
                .filter_map(|source| start_native(source).ok())
                .filter_map(|source| validation::proven_id(&on_local_root(&source_root, &source)))
                .collect();
            dest_ids
                .iter()
                .map(|id| id.is_some_and(|id| source_ids.contains(&id)))
                .collect()
        }
        None if !Arc::ptr_eq(source_volume, dest_volume) => vec![false; dest_paths.len()],
        None => {
            let source_keys: HashSet<_> = source_paths.iter().map(|source| same_item_key(source)).collect();
            dest_paths
                .iter()
                .map(|dest| source_keys.contains(&same_item_key(dest)))
                .collect()
        }
    }
}
