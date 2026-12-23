//! One-pass subtree extraction for SEQUENTIAL archives (compressed tar, 7z).
//!
//! A per-entry read of a sequential archive re-decodes the whole prefix in front
//! of each entry ([`super::format::ArchiveFormat::is_sequential`]), so extracting
//! a subtree file-by-file is O(n²). The one-pass path decodes the stream ONCE: a
//! `spawn_blocking` producer (`tar::stream_pass` / `sevenz::stream_subtree`,
//! picked by the index's `EntryStore`) drives a single decoder over the archive
//! and, for each wanted FILE member (in ARCHIVE order), emits a header frame,
//! its data chunks, and an end frame through one bounded channel. This module is that
//! channel: the producer's send side ([`SubtreeTx`]) and the consumer
//! ([`SubtreeExtractReader`]), which pulls members one at a time and streams each
//! member's bytes to the destination's safe-write path. It knows no format.
//!
//! **Files only.** The producer yields file (and symlink) members, never
//! directories: the directory structure comes from the parsed tree (cheap, no
//! decode), so the copy engine creates the destination folders from the index and
//! reserves this one-pass decode for the byte-carrying entries. That also sidesteps
//! synthetic directories (implied by a file prefix, with no archive entry) and
//! empty explicit directories, which the tree has but the byte stream doesn't.
//!
//! **A member ends on its END frame**, which the producer sends only once the
//! member's integrity check passed (a checksum's verdict can come after its
//! last byte), ❌ never on the next header: a member decoded and dropped
//! between two wanted ones may fail, and that failure belongs to the extract
//! (the next [`SubtreeExtractReader::next_member`]), never to the finished file
//! before it. A stream that moves on or closes mid-member is `Corrupt`.
//!
//! **Moving past a member unread RELEASES it** ([`SubtreeExtractReader::advance`]):
//! the producer's next `send_chunk` refuses, and it skips the member's rest, a
//! seek where the format can (a RAR entry outside a solid group), else a
//! decode it drops. A file skipped on a conflict costs a few chunks, ❌ never
//! its whole decode, where the format allows.
//!
//! **Every dropped chunk PULSES** ([`SubtreeTx::pulse`]), so a consumer sees a
//! drain (a solid prefix, a released member's rest) one
//! [`ExtractStep::Draining`] per chunk and can stop or park there; a consumer
//! that doesn't take them parks the producer, as a paused copy should. The
//! cost: the producer decodes at most the channel's depth ahead of the
//! consumer through members nobody wants.
//!
//! **Cancellation** is drop-based, like [`super::reader::ArchiveEntryReader`]:
//! dropping the reader drops the channel receiver, so the producer's next send
//! (a pulse included) fails and it stops decoding.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use tokio::sync::mpsc;

use cmdr_fs::metadata::Xattr;

use super::error::ArchiveError;

/// Channel depth for the member/chunk frame stream. Peak in-flight decoded
/// memory is `CHANNEL_CAPACITY × CHUNK_SIZE`, independent of the subtree's size.
const CHANNEL_CAPACITY: usize = 4;

/// One file member the one-pass extractor yields: its sanitized inner path,
/// uncompressed size, and date, all from the parsed tree (so the size matches the
/// copy scan totals and the date matches the listing).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubtreeMember {
    /// Sanitized inner path (the index key), `/`-separated, no surrounding slashes.
    pub inner_path: String,
    /// Uncompressed size in bytes.
    pub size: u64,
    /// Last-modified time as a Unix timestamp in seconds, as the tree recorded
    /// it, so an extracted file keeps the member's date.
    pub modified: Option<i64>,
    /// The permission bits the archive recorded, so an extracted executable
    /// stays one. `None` when the format recorded none.
    pub mode: Option<u32>,
    /// The xattrs the archive carries for the member (its pax records and its
    /// paired `._name` sidecar), which the parse already read.
    pub xattrs: Vec<Xattr>,
}

/// The frames the producer sends over the single channel: a member header, that
/// member's data chunks, its end, then the next member header, and so on.
pub(super) enum SubtreeFrame {
    Member(SubtreeMember),
    Chunk(Vec<u8>),
    /// The current member's bytes are all out and its integrity check passed.
    End,
    /// One chunk decoded and dropped (a member nobody wants, decoded only to
    /// reach the next one), so the consumer can stop or park between chunks of
    /// a drain, and a parked consumer parks the producer.
    Pulse,
}

/// What became of the member being delivered, asked once a send of its bytes
/// was refused or its bytes ran out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Delivery {
    /// Every byte went out: verify, then [`SubtreeTx::send_end`].
    Whole,
    /// The consumer moved past it unread: stop sending it, and skip the rest
    /// (seek where the format can, else decode and drop with pulses).
    Released,
    /// The consumer dropped the reader: stop decoding.
    Gone,
}

/// The producer's send side. Blocking sends (used only from the `spawn_blocking`
/// producer thread); each returns `false` once the consumer has dropped the
/// reader, so the producer stops decoding (the cancel path).
pub(super) struct SubtreeTx {
    tx: mpsc::Sender<Result<SubtreeFrame, ArchiveError>>,
    /// Members announced so far.
    sent: AtomicU64,
    /// The consumer's side: the latest member (by announce count) it let go of.
    released: Arc<AtomicU64>,
}

impl SubtreeTx {
    /// Announces the next file member. Returns `false` if the consumer is gone.
    pub(super) fn send_member(&self, member: SubtreeMember) -> bool {
        self.sent.fetch_add(1, Ordering::AcqRel);
        self.tx.blocking_send(Ok(SubtreeFrame::Member(member))).is_ok()
    }

    /// Sends one decoded data chunk of the current member. Returns `false` if the
    /// consumer is gone or let the member go (matches
    /// [`pump_chunks`](super::reader::pump_chunks)'s `emit` contract); ask
    /// [`delivery`](Self::delivery) which.
    pub(super) fn send_chunk(&self, chunk: Vec<u8>) -> bool {
        !self.is_released() && self.tx.blocking_send(Ok(SubtreeFrame::Chunk(chunk))).is_ok()
    }

    /// Ends the current member, sent only once its integrity check passed (a
    /// failed one sends the error instead). Returns `false` if the consumer is
    /// gone.
    pub(super) fn send_end(&self) -> bool {
        self.tx.blocking_send(Ok(SubtreeFrame::End)).is_ok()
    }

    /// One chunk decoded and dropped. Returns `false` if the consumer is gone,
    /// so a drain asks it per chunk as its `closed` check, negated.
    pub(super) fn pulse(&self) -> bool {
        self.tx.blocking_send(Ok(SubtreeFrame::Pulse)).is_ok()
    }

    /// Reports a decode / byte-source failure to the consumer (best-effort).
    pub(super) fn send_err(&self, err: ArchiveError) {
        let _ = self.tx.blocking_send(Err(err));
    }

    /// What became of the member being delivered (see [`Delivery`]).
    pub(super) fn delivery(&self) -> Delivery {
        if self.is_closed() {
            Delivery::Gone
        } else if self.is_released() {
            Delivery::Released
        } else {
            Delivery::Whole
        }
    }

    /// Whether the consumer let the member being delivered go.
    fn is_released(&self) -> bool {
        let sent = self.sent.load(Ordering::Acquire);
        sent > 0 && self.released.load(Ordering::Acquire) >= sent
    }

    /// Whether the consumer dropped the reader. A key derivation, which sends
    /// nothing for a long while, asks this.
    pub(super) fn is_closed(&self) -> bool {
        self.tx.is_closed()
    }
}

/// The consumer side of the one-pass extractor: pull members with
/// [`next_member`](Self::next_member), then drain each member's bytes with
/// [`next_chunk`](Self::next_chunk) before advancing.
pub struct SubtreeExtractReader {
    rx: mpsc::Receiver<Result<SubtreeFrame, ArchiveError>>,
    /// Where the current member is.
    current: Current,
    /// Members received so far, which numbers the current one for a release.
    received: u64,
    /// Shared with the producer: the latest member this reader let go of.
    released: Arc<AtomicU64>,
    /// Whether the producer has finished (channel closed or errored).
    done: bool,
}

/// The member [`SubtreeExtractReader`] is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Current {
    /// None open: before the first member, or after one's end.
    None,
    /// Being read, with the bytes it still owes.
    Reading(u64),
    /// Moved past unread: what's left of it is drained, never handed out.
    Released,
}

/// One step of [`SubtreeExtractReader::advance`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExtractStep {
    /// The next file member; read its bytes with
    /// [`next_chunk`](SubtreeExtractReader::next_chunk).
    Member(SubtreeMember),
    /// One chunk drained on the way (the rest of a member moved past, or one
    /// nobody wants decoded to reach the next): no member yet. A caller that
    /// can stop or park does so here, between chunks.
    Draining,
    /// The subtree is exhausted.
    Done,
}

impl SubtreeExtractReader {
    /// A reader plus the send side its producer writes to. The format's producer
    /// (`EntryStore::spawn_subtree_extract` picks it) runs on `spawn_blocking`
    /// and owns the `SubtreeTx`; dropping it unsent closes the channel, so the
    /// reader yields no members.
    pub(super) fn channel() -> (Self, SubtreeTx) {
        let (tx, rx) = mpsc::channel(CHANNEL_CAPACITY);
        let released = Arc::new(AtomicU64::new(0));
        let reader = Self {
            rx,
            current: Current::None,
            received: 0,
            released: Arc::clone(&released),
            done: false,
        };
        let tx = SubtreeTx {
            tx,
            sent: AtomicU64::new(0),
            released,
        };
        (reader, tx)
    }

    /// A reader whose first [`next_member`](Self::next_member) fails with `err`,
    /// for a request refused before any producer starts. Callable from async
    /// code: the channel is empty, so the send can't block.
    pub(super) fn failed(err: ArchiveError) -> Self {
        let (reader, tx) = Self::channel();
        // An empty channel with room for `CHANNEL_CAPACITY` frames takes it.
        let _ = tx.tx.try_send(Err(err));
        reader
    }

    /// Advances to the next file member, or `Ok(None)` at the end of the
    /// subtree. A member still being read is let go of (see
    /// [`advance`](Self::advance)).
    pub async fn next_member(&mut self) -> Result<Option<SubtreeMember>, ArchiveError> {
        loop {
            match self.advance().await? {
                ExtractStep::Member(member) => return Ok(Some(member)),
                ExtractStep::Draining => {}
                ExtractStep::Done => return Ok(None),
            }
        }
    }

    /// One step toward the next file member, at most one frame: the member, a
    /// chunk drained on the way, or the end.
    ///
    /// A member still being read is RELEASED first: the producer stops sending
    /// it, and skips the rest (a seek where the format can, else a decode that
    /// pulses per dropped chunk), so passing a file costs a few chunks of it
    /// where the format allows, ❌ never all of it.
    pub async fn advance(&mut self) -> Result<ExtractStep, ArchiveError> {
        if let Current::Reading(_) = self.current {
            self.released.store(self.received, Ordering::Release);
            self.current = Current::Released;
        }
        if self.done {
            return Ok(ExtractStep::Done);
        }
        let draining = self.current == Current::Released;
        match self.recv().await? {
            Some(SubtreeFrame::Member(member)) => {
                // A released member may stop without its end.
                self.received += 1;
                self.current = Current::Reading(member.size);
                Ok(ExtractStep::Member(member))
            }
            Some(SubtreeFrame::Pulse) => Ok(ExtractStep::Draining),
            Some(SubtreeFrame::Chunk(_)) if draining => Ok(ExtractStep::Draining),
            Some(SubtreeFrame::End) if draining => {
                self.current = Current::None;
                Ok(ExtractStep::Draining)
            }
            // The producer always sends a member header before its chunks and
            // its end, so either with no open member is a protocol violation.
            Some(SubtreeFrame::Chunk(_) | SubtreeFrame::End) => self.broken("member data before its header"),
            None => Ok(ExtractStep::Done),
        }
    }

    /// The next decoded chunk of the CURRENT member, or `Ok(None)` at the
    /// member's end, which comes only after its integrity check passed. Call
    /// [`next_member`](Self::next_member) to advance after `None`.
    ///
    /// The member is held to the size its header declared: a chunk past it, or
    /// an end short of it, is `Corrupt`.
    pub async fn next_chunk(&mut self) -> Result<Option<Vec<u8>>, ArchiveError> {
        let Current::Reading(owed) = self.current else {
            return Ok(None);
        };
        match self.recv().await {
            Ok(Some(SubtreeFrame::Chunk(chunk))) => match owed.checked_sub(chunk.len() as u64) {
                Some(left) => {
                    self.current = Current::Reading(left);
                    Ok(Some(chunk))
                }
                None => self.broken("the producer sent more bytes than the member's size"),
            },
            Ok(Some(SubtreeFrame::End)) if owed == 0 => {
                self.current = Current::None;
                Ok(None)
            }
            Ok(Some(SubtreeFrame::End)) => self.broken("a member ended short of its size"),
            // Without its end, nothing vouched for the member's bytes.
            Ok(Some(SubtreeFrame::Member(_))) => self.broken("the next member began before this one ended"),
            Ok(Some(SubtreeFrame::Pulse)) => self.broken("a dropped chunk inside a delivered member"),
            Ok(None) => self.broken("the stream ended mid-member"),
            Err(err) => {
                self.current = Current::None;
                Err(err)
            }
        }
    }

    /// Fails the open member on a broken protocol, and the stream with it.
    fn broken<T>(&mut self, what: &str) -> Result<T, ArchiveError> {
        self.current = Current::None;
        self.done = true;
        Err(ArchiveError::Corrupt(format!("subtree extract: {what}")))
    }

    /// Receives one frame, mapping a producer error to `Err` (and marking the
    /// stream done so no further frame is awaited).
    async fn recv(&mut self) -> Result<Option<SubtreeFrame>, ArchiveError> {
        match self.rx.recv().await {
            Some(Ok(frame)) => Ok(Some(frame)),
            Some(Err(err)) => {
                self.done = true;
                Err(err)
            }
            None => {
                self.done = true;
                Ok(None)
            }
        }
    }
}
