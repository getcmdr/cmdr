//! Which source answers a `list_dir`, across every member of the folder's share.
//!
//! A read addressed to one member of a proven same-share, same-account group
//! (`location::same_share`) is answered by the first member and source, in order:
//!
//! 1. a LIVE index that lists the folder (`source: index`),
//! 2. one live readdir of a connected member (`source: live`, `live.rs`),
//! 3. the FRESHEST index a not-connected member left on disk (`source: offlineIndex`).
//!
//! The volume asked comes first within each tier, so a group of one reads exactly
//! as a single volume does. An answer from a sibling carries `via: { volumeId }`
//! naming the volume asked, beside its own `location`: the model never picks the
//! 220-folder offline index over the live share, and never has to know there
//! were two. With nothing able to answer: `volumeNotConnected`.

use super::live::LiveReadConfig;
use super::{
    IndexReach, ListDirAnswer, ListDirRefusal, ListOptions, LiveAsk, Reading, Shaping, VolumeBlock, VolumeView,
    answer_from_index, answer_live,
};
use crate::ctx::CallCtx;
use crate::host::{Host, IndexReads};
use crate::place::{ResolvedLocation, VolumeFacts, volume_not_connected};
use crate::read::inside;
use crate::tool::Failure;

/// What a live read needs besides the host's seams: the call and the read's budgets,
/// injected so the tests can shrink the deadline.
pub(crate) struct LiveDeps<'a> {
    /// The call: its Stop, the places the host's door already walked, and the ground it was given.
    pub call: &'a CallCtx,
    pub cfg: LiveReadConfig,
}

/// Answer a `list_dir` on `resolved` from the best source any member of its share
/// has. See the module doc for the order.
pub(crate) async fn answer_read(
    host: &Host,
    facts: &VolumeFacts,
    resolved: &ResolvedLocation,
    opts: &ListOptions,
    deps: LiveDeps<'_>,
) -> Result<ListDirAnswer, Failure<ListDirRefusal>> {
    let call = deps.call;
    let Some(index) = inside::index_reads(host, call) else {
        return Err(Failure::Unavailable("drive index"));
    };
    let index = index.as_ref();
    let shaping = Shaping::of(host, call);
    let readers = facts.readers(resolved);

    for reader in readers.iter().filter(|r| r.live) {
        let index_id = reader.index.volume_id.as_str();
        // Before the rows: a rescan that ends in between doesn't vouch for rows read without it.
        let mut view = connected_view(host, call, index, reader);
        let rows = index
            .list_children(index_id, &reader.location.path)
            .map_err(Failure::internal)?;
        if let Some(rows) = rows {
            // Resolved ONCE, then asked per row: without the walked ground, a folder
            // mid-walk reads as a settled floor.
            view.walked_roots = index.walked_roots(index_id);
            let answer = answer_from_index(index, &shaping, &reader.location, index_id, &rows, &view, opts)?;
            return Ok(stamped(accountable(call, answer), reader));
        }
    }

    if let Some(reader) = readers.iter().find(|r| r.live) {
        let view = connected_view(host, call, index, reader);
        let answer = answer_live(LiveAsk {
            host,
            resolved: reader,
            facts,
            opts,
            view: &view,
            call,
            cfg: deps.cfg,
        })
        .await;
        return answer.map(|reading| stamped(reading, reader));
    }

    // Freshest first; stable, so the volume asked wins a tie.
    let mut offline: Vec<&ResolvedLocation> = readers.iter().filter(|r| r.index.stored).collect();
    offline.sort_by_key(|r| std::cmp::Reverse(r.index.stored_as_of));
    for reader in offline {
        let index_id = reader.index.volume_id.as_str();
        let rows = index
            .list_children(index_id, &reader.location.path)
            .map_err(Failure::internal)?;
        if let Some(rows) = rows {
            // No walk runs on a volume with no instance, so nothing on the page moves.
            let view = VolumeView {
                enabled: false,
                freshness: None,
                missed: None,
                block: volume_block(host, call, &reader.location.volume_id),
                walked_roots: Vec::new(),
                reach: IndexReach::Offline {
                    name: reader.name.clone(),
                    as_of: reader.index.stored_as_of,
                },
            };
            let answer = answer_from_index(index, &shaping, &reader.location, index_id, &rows, &view, opts)?;
            return Ok(stamped(accountable(call, answer), reader));
        }
    }

    Ok(ListDirAnswer::of(Reading::Missed(volume_not_connected(
        facts, resolved,
    ))))
}

/// `reading` without what its other rows add up to, when some of them can be outside the caller's grant: the
/// folder's total doesn't count those.
fn accountable(call: &CallCtx, mut reading: Reading) -> Reading {
    if let (Some(ground), Reading::Listed(listing)) = (&call.scope, &mut reading)
        && ground.leaves_out_below(&listing.location.path)
    {
        listing.remainder = None;
    }
    reading
}

/// The volume's name, capacity, and free space, as the host last measured them. No space for a caller with a
/// grant: it counts everything on the volume.
fn volume_block(host: &Host, call: &CallCtx, volume_id: &str) -> VolumeBlock {
    let space = host.space().filter(|_| call.scope.is_none());
    VolumeBlock::new(volume_id.to_string(), space.and_then(|space| space.space(volume_id)))
}

/// A connected member's view: its index's own status, and its space as polled.
fn connected_view(host: &Host, call: &CallCtx, index: &dyn IndexReads, reader: &ResolvedLocation) -> VolumeView {
    let status = index.volume_status(&reader.index.volume_id);
    VolumeView {
        missed: status.missed_on(Some(std::slice::from_ref(&reader.location.path))),
        enabled: status.enabled,
        freshness: status.freshness,
        block: volume_block(host, call, &reader.location.volume_id),
        walked_roots: Vec::new(),
        reach: IndexReach::Connected,
    }
}

/// Marks an answer a sibling gave with `via`, the volume asked: its misses too,
/// so a live read that stalled on the sibling doesn't read as the asked one's.
fn stamped(reading: Reading, reader: &ResolvedLocation) -> ListDirAnswer {
    ListDirAnswer {
        reading,
        via: reader.via.clone(),
    }
}
