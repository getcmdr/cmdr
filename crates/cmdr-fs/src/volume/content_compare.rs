//! Compares two files byte for byte, each on any volume: the one answer to "are
//! these the same file?" that a conflict prompt, "skip identical", and folder
//! sync all ask.
//!
//! The contract:
//!
//! - A stream whose declared length (`StreamLength::Known`) isn't the caller's
//!   `expected_size`, or the other side's, is `Differs` before a byte is read;
//!   two files expected empty are `Same` without opening either.
//! - The bytes are compared in lockstep, re-sliced so differently sized chunks
//!   line up, stopping at the first differing byte or a side that ends early.
//! - Two sides that end together short of the length one promised (declared,
//!   or the caller's `expected_size`) are `Unreadable`, ❌ never `Same`: a read
//!   that stops early on both (a backend capping its reads, MTP's empty-chunk
//!   terminator) would otherwise vouch for bytes nobody compared.
//! - A read that fails or goes silent past [`READ_STALL_LIMIT`] is
//!   `Unreadable(side)`, ❌ never `Differs`.
//! - ❌ A read is never dropped mid-chunk (that wedges MTP): every read runs in
//!   a detached task on the caller's runtime, and the comparison only ever stops
//!   waiting on a CHANNEL (`rt::time::timeout` around a `recv`, never around a
//!   read). A stopped comparison drops its end; the task finishes the read in
//!   flight, lets go of the stream (`cancel_and_release`), and ends.
//! - Cancel is checked between chunks and while waiting for one; a cancelled
//!   comparison answers nothing (`None`), never a verdict.
//! - **Two sides that may share one pipe read in turns** ([`shares_one_pipe`]):
//!   one bounded window of one side, then the same window of the other, each
//!   read to its end before the next starts. ❌ Never two live streams on one
//!   single-pipe device: an MTP read session holds the device between chunks,
//!   so a second stream would wait on the first forever.
//!
//! Builds for the browser too: it needs only `rt`'s spawn and clock, so the
//! write engine calls it with no `cfg`. Why each choice: `DETAILS.md`
//! § "Comparing two files' contents".

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

use crate::app_path::AppPath;
use crate::log_error::LogError;
use crate::log_private::LogPrivate;
use crate::rt::Runtime;
use crate::volume::{StreamLength, Volume, VolumeError, VolumeReadStream};

/// How long a read may go without delivering a chunk (or, in turns, a window)
/// before its side counts as unreadable. A sleeping NAS wakes within it, a dead
/// mount never does.
const READ_STALL_LIMIT: Duration = Duration::from_secs(120);

/// Chunks each reader may hold ready ahead of the comparison: enough that both
/// sides read while the other is compared, little enough that memory stays at a
/// few chunks.
const READ_AHEAD: usize = 2;

/// The bytes one turn reads of one side when the two read in turns: large
/// enough that a phone's per-request cost amortizes, small enough that both
/// windows sit in memory at once without notice.
const TURN_WINDOW: usize = 4 * 1024 * 1024;

/// Which of the two files a verdict is about, in the order
/// [`compare_files`] took them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompareSide {
    /// The first file.
    Left,
    /// The second file.
    Right,
}

/// What comparing two files' bytes found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContentVerdict {
    /// Every byte matched, and both ended together.
    Same,
    /// A byte, or the length, differs.
    Differs,
    /// This side couldn't be read (an open or a read failed, or it went silent
    /// past the stall limit), so nothing is known about the bytes.
    Unreadable(CompareSide),
}

/// Compares `left` and `right` (each a volume and a file on it) byte for byte.
///
/// `expected_size` is the size both sides listed, when the caller knows one: a
/// stream declaring any other length is `Differs` unread, and `Some(0)` is
/// `Same` unopened. `on_bytes` hears each run of bytes compared (per chunk; a
/// caller throttles what it shows). `None` when `cancel` fired first.
///
/// Reads run as detached tasks on `runtime`, so a comparison can stop at any
/// moment without dropping a read mid-chunk.
pub async fn compare_files(
    left: (&Arc<dyn Volume>, &AppPath),
    right: (&Arc<dyn Volume>, &AppPath),
    expected_size: Option<u64>,
    runtime: &Runtime,
    cancel: &CancellationToken,
    on_bytes: &(dyn Fn(u64) + Sync),
) -> Option<ContentVerdict> {
    if cancel.is_cancelled() {
        return None;
    }
    if expected_size == Some(0) {
        return Some(ContentVerdict::Same);
    }
    let waits = Waits {
        cancel,
        stall_limit: READ_STALL_LIMIT,
    };
    if shares_one_pipe(&**left.0, &**right.0) {
        return compare_in_turns(left, right, expected_size, runtime, &waits, on_bytes).await;
    }
    let mut left = Reader::start(CompareSide::Left, left, expected_size, runtime);
    let mut right = Reader::start(CompareSide::Right, right, expected_size, runtime);
    compare_streams(&mut left, &mut right, expected_size, &waits, on_bytes).await
}

/// Whether two volumes may sit on one serial pipe, so two live streams would
/// queue on each other: a volume that runs one operation at a time
/// (`max_concurrent_ops() == 1`: an MTP phone, an archive) facing itself or
/// another volume of its own kind (two storages of one phone).
///
/// A single-pipe volume facing another KIND of volume reads both at once: a
/// phone and the Mac's disk share no pipe, and reading an archive in windows
/// would decompress it from the start once per window.
pub fn shares_one_pipe(left: &dyn Volume, right: &dyn Volume) -> bool {
    let serial = left.max_concurrent_ops() == 1 || right.max_concurrent_ops() == 1;
    let same = std::ptr::addr_eq(left, right) || left.backend_kind() == right.backend_kind();
    serial && same
}

/// The lockstep comparison over two started readers.
async fn compare_streams(
    left: &mut Reader,
    right: &mut Reader,
    expected_size: Option<u64>,
    waits: &Waits<'_>,
    on_bytes: &(dyn Fn(u64) + Sync),
) -> Option<ContentVerdict> {
    let (left_open, right_open) = tokio::join!(left.opened(waits), right.opened(waits));
    let mut declared = Vec::with_capacity(2);
    for (side, opened) in [(CompareSide::Left, &left_open), (CompareSide::Right, &right_open)] {
        match opened {
            Opened::Stopped => return None,
            Opened::Failed => return Some(ContentVerdict::Unreadable(side)),
            Opened::Length(StreamLength::Known(len)) => declared.push(*len),
            Opened::Length(_) => {}
        }
    }
    // The length each side promised: its declared one, else the caller's.
    let promised = [&left_open, &right_open].map(|opened| match opened {
        Opened::Length(StreamLength::Known(len)) => Some(*len),
        _ => expected_size,
    });
    let disagrees = |len: &u64| expected_size.is_some_and(|expected| *len != expected);
    if declared.iter().any(disagrees) || matches!(declared[..], [l, r] if l != r) {
        return Some(ContentVerdict::Differs);
    }
    left.proceed();
    right.proceed();

    let mut compared = 0u64;
    loop {
        if waits.cancel.is_cancelled() {
            return None;
        }
        let (left_fill, right_fill) = tokio::join!(left.fill(waits), right.fill(waits));
        for fill in [left_fill, right_fill] {
            match fill {
                Fill::Stopped => return None,
                Fill::Failed(side) => return Some(ContentVerdict::Unreadable(side)),
                Fill::Ready => {}
            }
        }
        let (ours, theirs) = (left.pending(), right.pending());
        match (ours.is_empty(), theirs.is_empty()) {
            // Both ended together, every byte matched: the same, unless they ended
            // short of what a side promised.
            (true, true) => {
                let short = [CompareSide::Left, CompareSide::Right]
                    .into_iter()
                    .zip(promised)
                    .find(|(_, promised)| promised.is_some_and(|len| len != compared));
                return Some(short.map_or(ContentVerdict::Same, |(side, _)| ContentVerdict::Unreadable(side)));
            }
            // One ended while the other still has bytes: a short read.
            (true, false) | (false, true) => return Some(ContentVerdict::Differs),
            (false, false) => {}
        }
        let run = ours.len().min(theirs.len());
        if ours[..run] != theirs[..run] {
            return Some(ContentVerdict::Differs);
        }
        left.consume(run);
        right.consume(run);
        compared += run as u64;
        on_bytes(run as u64);
    }
}

/// The comparison for two sides on one pipe: a window of the left, THEN the
/// same window of the right, each read whole before the other starts.
async fn compare_in_turns(
    left: (&Arc<dyn Volume>, &AppPath),
    right: (&Arc<dyn Volume>, &AppPath),
    expected_size: Option<u64>,
    runtime: &Runtime,
    waits: &Waits<'_>,
    on_bytes: &(dyn Fn(u64) + Sync),
) -> Option<ContentVerdict> {
    let mut offset = 0u64;
    loop {
        if waits.cancel.is_cancelled() {
            return None;
        }
        let ours = match read_turn(left, offset, runtime, waits).await {
            Turn::Bytes(bytes) => bytes,
            Turn::Failed => return Some(ContentVerdict::Unreadable(CompareSide::Left)),
            Turn::Stopped => return None,
        };
        let theirs = match read_turn(right, offset, runtime, waits).await {
            Turn::Bytes(bytes) => bytes,
            Turn::Failed => return Some(ContentVerdict::Unreadable(CompareSide::Right)),
            Turn::Stopped => return None,
        };
        let run = ours.len().min(theirs.len());
        if ours[..run] != theirs[..run] || ours.len() != theirs.len() {
            return Some(ContentVerdict::Differs);
        }
        if run > 0 {
            on_bytes(run as u64);
        }
        offset += run as u64;
        // A short window is the end of both files, which must be where the
        // caller expected them to end: nothing says which side stopped early.
        if run < TURN_WINDOW {
            return Some(match expected_size {
                Some(expected) if expected != offset => ContentVerdict::Unreadable(CompareSide::Left),
                _ => ContentVerdict::Same,
            });
        }
    }
}

enum Turn {
    Bytes(Vec<u8>),
    Failed,
    Stopped,
}

/// One window of one side, read in a detached task: the wait gives up on the
/// channel, ❌ never on the read.
async fn read_turn(
    (volume, path): (&Arc<dyn Volume>, &AppPath),
    offset: u64,
    runtime: &Runtime,
    waits: &Waits<'_>,
) -> Turn {
    let (send, answer) = oneshot::channel();
    let volume = Arc::clone(volume);
    let owned = path.to_owned();
    // Detached on purpose: a comparison that stops drops `answer`, and this task
    // finishes its read and answers nobody.
    drop(runtime.spawn(async move {
        let read = read_window(&*volume, &owned, offset, TURN_WINDOW).await;
        if let Err(error) = &read {
            failed(&owned, error);
        }
        let _ = send.send(read);
    }));
    tokio::select! {
        biased;
        () = waits.cancel.cancelled() => Turn::Stopped,
        got = crate::rt::time::timeout(waits.stall_limit, answer) => match got {
            Ok(Ok(Ok(bytes))) => Turn::Bytes(bytes),
            // The read failed, the task died without a word, or nothing came in time.
            Ok(Ok(Err(_)) | Err(_)) | Err(_) => Turn::Failed,
        },
    }
}

/// `[offset, offset + len)` of `path`, shorter only at the end of the file: one
/// positioned read where the backend has one (`read_range`), else a stream from
/// `offset` read to `len` and let go.
async fn read_window(volume: &dyn Volume, path: &AppPath, offset: u64, len: usize) -> Result<Vec<u8>, VolumeError> {
    match volume.read_range(path, offset, len).await {
        Err(VolumeError::NotSupported) => {}
        read => return read,
    }
    let mut stream = match volume.open_read_stream_at_offset(path, offset).await {
        Err(VolumeError::NotSupported) if offset == 0 => volume.open_read_stream(path).await?,
        opened => opened?,
    };
    let mut bytes = Vec::with_capacity(len);
    while bytes.len() < len {
        match stream.next_chunk().await {
            Some(Ok(chunk)) => bytes.extend_from_slice(&chunk),
            Some(Err(error)) => return Err(error),
            // The end of the file: nothing left to let go of.
            None => return Ok(bytes),
        }
    }
    bytes.truncate(len);
    // Stopped short of the end: let go of what the stream holds (MTP's session)
    // rather than wait for the drop.
    stream.cancel_and_release().await;
    Ok(bytes)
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
    Failed(CompareSide),
    Stopped,
}

/// One side's stream as the comparison sees it: a channel from its reader task,
/// and the chunk being compared.
struct Reader {
    side: CompareSide,
    pieces: mpsc::Receiver<Piece>,
    /// Lets the task read past the open, once both declared lengths agree.
    go: Option<oneshot::Sender<()>>,
    chunk: Vec<u8>,
    at: usize,
    ended: bool,
}

impl Reader {
    /// Opens `path` and reads it ahead in its own task on `runtime`.
    fn start(
        side: CompareSide,
        (volume, path): (&Arc<dyn Volume>, &AppPath),
        size: Option<u64>,
        runtime: &Runtime,
    ) -> Self {
        let (send, pieces) = mpsc::channel(READ_AHEAD);
        let (go, gone_ahead) = oneshot::channel::<()>();
        let volume = Arc::clone(volume);
        let path = path.to_owned();
        // Detached on purpose: the comparison drops its end of the channel when it
        // stops, and this task notices at its next send, after the read in flight.
        drop(runtime.spawn(async move {
            // The foreground open, hinted: SMB reads a small file in one compound
            // round trip.
            let mut stream = match volume.open_read_stream_with_hint(&path, size).await {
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
    /// Dropping the `recv` on either loses nothing: it's cancel-safe, and the
    /// read it waits on runs in the reader's own task.
    async fn receive(&mut self, waits: &Waits<'_>) -> Received {
        tokio::select! {
            biased;
            () = waits.cancel.cancelled() => Received::Stopped,
            got = crate::rt::time::timeout(waits.stall_limit, self.pieces.recv()) => match got {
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
        "content compare: can't read {}: {}",
        LogPrivate::file_path(path),
        LogError(error)
    );
}

enum Received {
    Piece(Piece),
    Silent,
    Stopped,
}
