//! Compares two files byte for byte, for `CompareBy::Content`. Host-only
//! (`cmdr_host`): it reads `cmdr_fs`'s `VolumeReadStream`s on the host's runtime.
//!
//! The contract:
//!
//! - Runs only for pairs whose sizes match (`Verdict::ContentPending`). A stream
//!   whose declared length (`StreamLength::Known`) isn't that size is `Differs`
//!   before a byte is read; two empty files are `Same` without opening either.
//! - Reads both streams in lockstep, re-slicing chunks so differently sized reads
//!   line up, and stops at the first differing byte or a stream that ends early.
//! - Answers a [`ContentOutcome`]; a read that fails or goes silent past
//!   `READ_STALL_LIMIT` is `Unreadable(side)`, never `Differs`.
//! - Each stream is opened and read in its own task on the host's runtime, a
//!   chunk or two ahead, so stopping (a difference, Cancel, a stall) drops only
//!   the channel: the task finishes the read in flight, releases the stream
//!   (`cancel_and_release`), and ends. ❌ A read future is never dropped mid-chunk
//!   (that wedges MTP).
//! - Cancel is checked between chunks and while waiting for one; a cancelled
//!   comparison answers nothing (`None`), never a verdict.
//!
//! Why each choice: `DETAILS.md` § "The content pass".

use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::log_error::LogError;
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::rt::Runtime;
use cmdr_fs::volume::{StreamLength, Volume, VolumeError, VolumeReadStream};
use futures_util::stream::{FuturesUnordered, StreamExt as _};
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

use crate::model::{ContentOutcome, ItemId, SyncSide};

/// How long a read may go without delivering a chunk before its side counts as
/// unreadable. The walk's listing limit: a sleeping NAS wakes within it, a dead
/// mount never does.
const READ_STALL_LIMIT: Duration = Duration::from_secs(120);

/// Chunks each reader may hold ready ahead of the comparison: enough that both
/// sides read while the other is compared, little enough that memory stays at a
/// few chunks per pair.
const READ_AHEAD: usize = 2;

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
/// run of bytes compared. One pair, under the same contract as
/// [`compare_contents`]; a caller running several bounds its own concurrency by
/// both volumes' `max_concurrent_ops` (Ask Cmdr's `find_copies` does).
pub async fn compare_content(
    left: (&Arc<dyn Volume>, &AppPath),
    right: (&Arc<dyn Volume>, &AppPath),
    expected_size: u64,
    runtime: &Runtime,
    cancel: &CancellationToken,
    on_bytes: &(dyn Fn(u64) + Sync),
) -> Option<ContentOutcome> {
    if cancel.is_cancelled() {
        return None;
    }
    if expected_size == 0 {
        return Some(ContentOutcome::Same);
    }
    let waits = Waits {
        cancel,
        stall_limit: READ_STALL_LIMIT,
    };
    let mut left = Reader::start(SyncSide::Left, left, expected_size, runtime);
    let mut right = Reader::start(SyncSide::Right, right, expected_size, runtime);
    compare_streams(&mut left, &mut right, expected_size, &waits, on_bytes).await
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

/// The lockstep comparison over two started readers.
async fn compare_streams(
    left: &mut Reader,
    right: &mut Reader,
    expected_size: u64,
    waits: &Waits<'_>,
    on_bytes: &(dyn Fn(u64) + Sync),
) -> Option<ContentOutcome> {
    let (left_open, right_open) = tokio::join!(left.opened(waits), right.opened(waits));
    for (side, opened) in [(SyncSide::Left, left_open), (SyncSide::Right, right_open)] {
        match opened {
            Opened::Stopped => return None,
            Opened::Failed => return Some(ContentOutcome::Unreadable(side)),
            Opened::Length(StreamLength::Known(len)) if len != expected_size => return Some(ContentOutcome::Differs),
            Opened::Length(_) => {}
        }
    }
    left.proceed();
    right.proceed();

    loop {
        if waits.cancel.is_cancelled() {
            return None;
        }
        let (left_fill, right_fill) = tokio::join!(left.fill(waits), right.fill(waits));
        for fill in [left_fill, right_fill] {
            match fill {
                Fill::Stopped => return None,
                Fill::Failed(side) => return Some(ContentOutcome::Unreadable(side)),
                Fill::Ready => {}
            }
        }
        let (ours, theirs) = (left.pending(), right.pending());
        match (ours.is_empty(), theirs.is_empty()) {
            // Both ended together, every byte matched.
            (true, true) => return Some(ContentOutcome::Same),
            // One ended while the other still has bytes: a short read.
            (true, false) | (false, true) => return Some(ContentOutcome::Differs),
            (false, false) => {}
        }
        let run = ours.len().min(theirs.len());
        if ours[..run] != theirs[..run] {
            return Some(ContentOutcome::Differs);
        }
        left.consume(run);
        right.consume(run);
        on_bytes(run as u64);
    }
}

/// What a comparison waits under: the caller's Cancel and the stall limit.
struct Waits<'a> {
    cancel: &'a CancellationToken,
    stall_limit: Duration,
}

/// What a reader task sends.
enum Piece {
    /// The stream opened, declaring this length.
    Opened(StreamLength),
    /// The next bytes.
    Chunk(Vec<u8>),
    /// The stream ended.
    End,
    /// The open or a read failed (logged by the reader).
    Failed,
}

enum Opened {
    Length(StreamLength),
    Failed,
    Stopped,
}

enum Fill {
    /// Bytes are buffered, or the stream ended.
    Ready,
    Failed(SyncSide),
    Stopped,
}

/// One side's stream as the comparison sees it: a channel from its reader task,
/// and the chunk being compared.
struct Reader {
    side: SyncSide,
    pieces: mpsc::Receiver<Piece>,
    /// Lets the task read past the open, once both declared lengths agree.
    go: Option<oneshot::Sender<()>>,
    chunk: Vec<u8>,
    at: usize,
    ended: bool,
}

impl Reader {
    /// Opens `path` and reads it ahead in its own task on `runtime`.
    fn start(side: SyncSide, (volume, path): (&Arc<dyn Volume>, &AppPath), size: u64, runtime: &Runtime) -> Self {
        let (send, pieces) = mpsc::channel(READ_AHEAD);
        let (go, gone_ahead) = oneshot::channel();
        let volume = Arc::clone(volume);
        let path = path.to_owned();
        // Detached on purpose: the comparison drops its end of the channel when it
        // stops, and this task notices at its next send, after the read in flight.
        drop(runtime.spawn(async move {
            // The foreground open, hinted: SMB reads a small file in one compound
            // round trip. `_for_scan` belongs inside a scan session, which this isn't.
            let mut stream = match volume.open_read_stream_with_hint(&path, Some(size)).await {
                Ok(stream) => stream,
                Err(error) => {
                    failed(&path, &error);
                    let _ = send.send(Piece::Failed).await;
                    return;
                }
            };
            let opened = send.send(Piece::Opened(stream.total_size())).await.is_ok();
            // Not a byte read until the comparison knows the lengths agree.
            if !opened || gone_ahead.await.is_err() {
                stream.cancel_and_release().await;
                return;
            }
            let mut next = read_piece(&path, stream.as_mut()).await;
            loop {
                let last = matches!(next, Piece::End | Piece::Failed);
                if send.send(next).await.is_err() {
                    // Nobody's comparing any more: let go of what the stream holds
                    // (MTP's device session) rather than waiting for the drop.
                    stream.cancel_and_release().await;
                    return;
                }
                if last {
                    return;
                }
                next = read_piece(&path, stream.as_mut()).await;
            }
        }));
        Self {
            side,
            pieces,
            go: Some(go),
            chunk: Vec::new(),
            at: 0,
            ended: false,
        }
    }

    /// Lets the reader go on past the open.
    fn proceed(&mut self) {
        if let Some(go) = self.go.take() {
            let _ = go.send(());
        }
    }

    async fn opened(&mut self, waits: &Waits<'_>) -> Opened {
        match self.receive(waits).await {
            Received::Piece(Piece::Opened(length)) => Opened::Length(length),
            Received::Stopped => Opened::Stopped,
            Received::Piece(_) | Received::Silent => Opened::Failed,
        }
    }

    /// Makes sure bytes are buffered, unless the stream has ended.
    async fn fill(&mut self, waits: &Waits<'_>) -> Fill {
        while self.at >= self.chunk.len() && !self.ended {
            match self.receive(waits).await {
                Received::Piece(Piece::Chunk(chunk)) => {
                    self.chunk = chunk;
                    self.at = 0;
                }
                Received::Piece(Piece::End) => self.ended = true,
                Received::Stopped => return Fill::Stopped,
                Received::Piece(Piece::Failed | Piece::Opened(_)) | Received::Silent => {
                    return Fill::Failed(self.side);
                }
            }
        }
        Fill::Ready
    }

    fn pending(&self) -> &[u8] {
        &self.chunk[self.at..]
    }

    fn consume(&mut self, bytes: usize) {
        self.at += bytes;
    }

    /// The next piece, unless Cancel fires or the reader goes silent first.
    /// Dropping the `recv` on either loses nothing: it's cancel-safe.
    async fn receive(&mut self, waits: &Waits<'_>) -> Received {
        tokio::select! {
            biased;
            () = waits.cancel.cancelled() => Received::Stopped,
            got = cmdr_fs::rt::time::timeout(waits.stall_limit, self.pieces.recv()) => match got {
                Ok(Some(piece)) => Received::Piece(piece),
                // The task ended without a word (it panicked), or nothing came in time.
                Ok(None) | Err(_) => Received::Silent,
            },
        }
    }
}

/// The stream's next chunk as a piece to send.
async fn read_piece(path: &AppPath, stream: &mut dyn VolumeReadStream) -> Piece {
    match stream.next_chunk().await {
        Some(Ok(chunk)) => Piece::Chunk(chunk),
        Some(Err(error)) => {
            failed(path, &error);
            Piece::Failed
        }
        None => Piece::End,
    }
}

fn failed(path: &AppPath, error: &VolumeError) {
    log::debug!(
        "sync content: can't read {}: {}",
        LogPrivate::file_path(path),
        LogError(error)
    );
}

enum Received {
    Piece(Piece),
    Silent,
    Stopped,
}

#[cfg(test)]
#[path = "content_test.rs"]
mod content_test;
