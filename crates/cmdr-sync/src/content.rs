//! Compares two files byte for byte, for `CompareBy::Content`. Host-only
//! (`cmdr_host`): it batches pairs over `cmdr_fs`'s one comparer,
//! `volume::content_compare::compare_files`, whose header holds the contract
//! (lockstep reads, short reads never `Same`, a failed or silent read
//! `Unreadable(side)`, ❌ never a read dropped mid-chunk, reads in turns on one
//! pipe, Cancel answering nothing).
//!
//! This module adds what a sync needs on top: only pairs whose sizes match are
//! compared (`Verdict::ContentPending`), a few at a time, each answered as a
//! [`ContentOutcome`] for its row.
//!
//! Why each choice: `DETAILS.md` § "The content pass".

use std::sync::Arc;

use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::rt::Runtime;
use cmdr_fs::volume::Volume;
use cmdr_fs::volume::content_compare::{CompareSide, ContentVerdict, compare_files};
use futures_util::stream::{FuturesUnordered, StreamExt as _};
use tokio_util::sync::CancellationToken;

use crate::model::{ContentOutcome, ItemId, SyncSide};

/// The most comparisons in flight at once, before the volumes' own ceilings.
const COMPARES_IN_FLIGHT: usize = 4;

/// One pair the content pass settles: the row it answers for, each side's path,
/// and the size both sides listed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContentPair {
    /// The pair row this comparison settles.
    pub item: ItemId,
    /// The file on the left volume.
    pub left: AppPathBuf,
    /// The file on the right volume.
    pub right: AppPathBuf,
    /// The size both sides listed (the precondition of a content comparison).
    pub size: u64,
}

/// What [`compare_contents`] reports while it runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContentEvent {
    /// `bytes` more of one pair compared on both sides. Per chunk; the host
    /// throttles what it shows.
    Read {
        /// Bytes compared since the last event, per side.
        bytes: u64,
    },
    /// A pair's comparison ended.
    Settled {
        /// The pair row.
        item: ItemId,
        /// What the bytes said.
        outcome: ContentOutcome,
    },
}

/// Compares `left` and `right` (each a volume and a file on it), both listed at
/// `expected_size` bytes. `None` when `cancel` fired first; `on_bytes` hears each
/// run of bytes compared.
async fn compare_content(
    left: (&Arc<dyn Volume>, &AppPath),
    right: (&Arc<dyn Volume>, &AppPath),
    expected_size: u64,
    runtime: &Runtime,
    cancel: &CancellationToken,
    on_bytes: &(dyn Fn(u64) + Sync),
) -> Option<ContentOutcome> {
    let verdict = compare_files(left, right, Some(expected_size), runtime, cancel, on_bytes).await?;
    Some(match verdict {
        ContentVerdict::Same => ContentOutcome::Same,
        ContentVerdict::Differs => ContentOutcome::Differs,
        ContentVerdict::Unreadable(CompareSide::Left) => ContentOutcome::Unreadable(SyncSide::Left),
        ContentVerdict::Unreadable(CompareSide::Right) => ContentOutcome::Unreadable(SyncSide::Right),
    })
}

/// Settles every pair in `pairs`, a few at a time: at most [`COMPARES_IN_FLIGHT`],
/// and never more than either volume runs operations at once (`max_concurrent_ops`:
/// one on an MTP phone, whose single pipe would only interleave two reads).
///
/// Each settled pair is one [`ContentEvent::Settled`], in the order they end.
/// Cancelling `cancel` stops the pass; pairs not settled by then get no event.
pub async fn compare_contents(
    left: &Arc<dyn Volume>,
    right: &Arc<dyn Volume>,
    pairs: Vec<ContentPair>,
    runtime: &Runtime,
    cancel: &CancellationToken,
    on_event: &(dyn Fn(ContentEvent) + Sync),
) {
    let slots = COMPARES_IN_FLIGHT
        .min(left.max_concurrent_ops())
        .min(right.max_concurrent_ops())
        .max(1);
    let on_bytes = |bytes: u64| on_event(ContentEvent::Read { bytes });
    let on_bytes: &(dyn Fn(u64) + Sync) = &on_bytes;
    let mut pairs = pairs.into_iter();
    let mut in_flight = FuturesUnordered::new();
    loop {
        while in_flight.len() < slots
            && let Some(pair) = pairs.next()
        {
            in_flight.push(async move {
                let outcome = compare_content(
                    (left, &pair.left),
                    (right, &pair.right),
                    pair.size,
                    runtime,
                    cancel,
                    on_bytes,
                )
                .await;
                (pair.item, outcome)
            });
        }
        match in_flight.next().await {
            Some((item, Some(outcome))) => on_event(ContentEvent::Settled { item, outcome }),
            // Cancelled: every comparison in flight answers `None` within a chunk.
            Some((_, None)) => return,
            None => return,
        }
    }
}

#[cfg(test)]
#[path = "content_test.rs"]
mod content_test;
