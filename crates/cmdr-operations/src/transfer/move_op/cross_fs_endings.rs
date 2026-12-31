//! How each item of a staged move ended, said once all of it is where it stays. A child of
//! `cross_fs.rs`; a move that stops before that says its own (`cross_fs_stop.rs`).

use std::collections::HashMap;
use std::path::PathBuf;

use cmdr_operation_log::types::SkipReason;

use crate::endings::{ItemEnding, NotLanded, Stayed};
use crate::locked_sources::LockedPlan;
use crate::scan_cache::ScanResult;
use crate::scan_source_tracker::count_left_behind;
use crate::state::WriteOperationState;

/// A link back up its own path.
const LINK_LOOP: NotLanded = NotLanded::because(SkipReason::LinkLoop);
/// A pipe, a socket, or a device, which has nothing to copy.
const SPECIAL_FILE: NotLanded = NotLanded::because(SkipReason::NoContent);
/// A Locked item the move leaves where it is.
pub(super) const LOCKED: NotLanded = NotLanded::because(SkipReason::Locked);

/// The move carries what `scan` found, and `already_in_place` picked items are where they were
/// asked to go.
pub(super) fn plan_endings(state: &WriteOperationState, scan: &ScanResult, already_in_place: usize) {
    state.endings.plan(scan.file_count + already_in_place, scan.total_bytes);
    state.settle(ItemEnding::InPlace, already_in_place);
}

/// Records how each item ended, after Phase 3: what `skipped` names stayed, with what's under it,
/// and everything else landed. Adds what never reached the copy: a Locked item kept out of it
/// keeps everything under it, and what the scan left out was never walked. Phase 4 keeps originals by the same set.
///
/// ❌ Never while Phases 2 and 3 run: a folder skipped whole stays with every file it holds, each
/// counted as it staged.
pub(super) fn settle_landed(
    state: &WriteOperationState,
    sources: &[PathBuf],
    scan: &ScanResult,
    locked: &LockedPlan,
    skipped: &mut HashMap<PathBuf, NotLanded>,
) {
    skipped.extend(locked.skipped().map(|path| (path.to_path_buf(), LOCKED)));
    skipped.extend(left_out_by_the_scan(scan).map(|(path, why)| (path.clone(), why)));
    let behind = count_left_behind(&scan.files, sources, skipped);
    landed(
        state,
        scan.total_bytes.saturating_sub(behind.bytes()),
        scan.file_count.saturating_sub(behind.files),
    );
    for &(why, items, bytes) in &behind.by_reason {
        state.settle(why.ending(bytes), items);
    }
    state.endings.sources_left_out(behind.top_level);
}

/// What the scan met and didn't list, so nothing of it is staged and it stays where it is.
pub(super) fn left_out_by_the_scan(scan: &ScanResult) -> impl Iterator<Item = (&PathBuf, NotLanded)> {
    let loops = scan.loops_left_out.iter().map(|link| (link, LINK_LOOP));
    loops.chain(scan.special_left_out.iter().map(|path| (path, SPECIAL_FILE)))
}

fn landed(state: &WriteOperationState, bytes: u64, items: usize) {
    let stayed = Stayed::Nothing;
    state.settle(ItemEnding::Landed { bytes, stayed }, items);
}
