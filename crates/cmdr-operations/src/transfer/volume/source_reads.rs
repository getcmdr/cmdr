//! What the engine learns from watching a source's reads: which side failed,
//! and whether the source delivered the length it declared.
//!
//! A destination's `write_from_stream` pulls the source's chunks itself, so a
//! read that fails mid-file comes back as the WRITE's error, with nothing in it
//! saying which volume broke. [`watch`] wraps the source stream before it's
//! handed over and remembers whether one of its reads failed, so the engine
//! labels the failure with the side that actually refused
//! (`transfer_error.rs::PathedVolumeError`).
//!
//! It also notes how far a source of unknown length is through its stored
//! bytes after each chunk ([`SourceReads::stored_read`]), which is what such a
//! file's progress is based on (`stream_pipe_measure.rs::Basis`).
//!
//! The same wrapper holds the source to its declared length (#538):
//! `StreamLength::Known(n)` promises exactly `n` bytes, and a destination that
//! copies until EOF would otherwise land a short or overlong file under the
//! user's name as done (and a move would then delete the original). A stream
//! that runs past `n` fails on the chunk that crosses it, and one that ends
//! short fails in place of its EOF, both as `SourceChanged`, so the
//! destination's write fails, drops its partial, and nothing lands. The check
//! sits in the stream rather than after the write so it reaches a SINGLE-SHOT
//! write too, which drains its source before anything touches the real name.

use cmdr_fs::app_path::AppPath;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use tokio_util::sync::CancellationToken;

use super::super::volume_outage;
use super::transfer_error::{PathRole, PathedVolumeError, failed_path_text};
use crate::types::ByteBudget;
use cmdr_fs::metadata::{CarriedMetadata, MetadataClasses};
use cmdr_fs::pluralize::pluralize_grouped;
use cmdr_fs::volume::{ScanStop, StoredProgress, StreamLength, VolumeError, VolumeReadStream};

/// Whether a watched source stream failed a read, and how far a source of
/// unknown length is through its stored bytes. Shared with the stream, which
/// the destination owns once the write starts.
pub(super) struct SourceReads {
    failed: Arc<AtomicBool>,
    stored_read: Arc<AtomicU64>,
}

impl SourceReads {
    fn new(failed: bool) -> Self {
        Self {
            failed: Arc::new(AtomicBool::new(failed)),
            stored_read: Arc::new(AtomicU64::new(0)),
        }
    }

    /// For a write that reads no stream (a link's target is already in hand):
    /// nothing it can fail on is the source's.
    pub(super) fn unwatched() -> Self {
        Self::new(false)
    }

    /// For a source that failed before any stream existed (a resume refused at
    /// its open): the failure is the source's.
    pub(super) fn failed() -> Self {
        Self::new(true)
    }

    /// How far a source of unknown length is through its stored bytes, as of
    /// the last chunk it handed out (`VolumeReadStream::stored_progress`). `0`
    /// for one that says nothing.
    pub(super) fn stored_read(&self) -> u64 {
        self.stored_read.load(Ordering::Acquire)
    }

    /// Whether the source is the side that failed.
    pub(super) fn source_failed(&self) -> bool {
        self.failed.load(Ordering::Acquire)
    }

    /// Labels a failed `write_from_stream` with the side that broke: the source,
    /// at `source_path`, when one of its reads failed, else the destination, at
    /// `dest_path`.
    pub(super) fn label(&self, error: VolumeError, source_path: &AppPath, dest_path: &AppPath) -> PathedVolumeError {
        if self.source_failed() {
            PathedVolumeError::new(PathRole::Source, source_path, error)
        } else {
            PathedVolumeError::new(PathRole::Destination, dest_path, error)
        }
    }
}

/// Wraps `stream`, read from `source_path`, so a failed read is remembered and
/// a stream that doesn't deliver `declared` fails. A read still waited for as `stop`
/// fires fails as `Cancelled` there and then (`None` when only the source may end it,
/// `stoppable_extract::stop_for_reads_of`). Everything else forwards untouched (a
/// wrapper stream forwards its inner stream's answers).
pub(super) fn watch(
    stream: Box<dyn VolumeReadStream>,
    source_path: &AppPath,
    declared: StreamLength,
    budget: Option<ByteBudget>,
    stop: Option<&CancellationToken>,
) -> (Box<dyn VolumeReadStream>, SourceReads) {
    let reads = SourceReads::new(false);
    let watched = Box::new(WatchedStream {
        inner: stream,
        failed: Arc::clone(&reads.failed),
        stored_read: Arc::clone(&reads.stored_read),
        source_path: failed_path_text(source_path),
        declared,
        delivered: 0,
        budget,
        stop: stop.cloned(),
    });
    (watched, reads)
}

struct WatchedStream {
    inner: Box<dyn VolumeReadStream>,
    failed: Arc<AtomicBool>,
    stored_read: Arc<AtomicU64>,
    /// What a `SourceChanged` names.
    source_path: String,
    declared: StreamLength,
    /// Bytes handed out so far.
    delivered: u64,
    /// The operation's byte budget, counted on what the stream really delivers.
    budget: Option<ByteBudget>,
    /// What ends a wait for the next chunk.
    stop: Option<CancellationToken>,
}

/// Until `token` fires; never, without one. A `select!` arm on it covers both cases, so a
/// watchdog that isn't armed (a small file's one request) costs one poll and no token.
pub(super) async fn fired(token: Option<&CancellationToken>) {
    match token {
        Some(token) => token.cancelled().await,
        None => std::future::pending().await,
    }
}

impl WatchedStream {
    /// The chunk as the destination should see it: a stream that broke its
    /// declared length turns into `SourceChanged`.
    fn held_to_length(&mut self, chunk: Option<Result<Vec<u8>, VolumeError>>) -> Option<Result<Vec<u8>, VolumeError>> {
        // The budget counts what the stream really delivers, declared length or none.
        if let (Some(budget), Some(Ok(bytes))) = (&self.budget, &chunk)
            && !budget.spend(bytes.len() as u64)
        {
            log::warn!(
                target: "copy",
                "source_reads: {} passed the operation's {} budget; failing the file rather than landing it",
                cmdr_fs::log_private::LogPrivate::file_path(&self.source_path),
                pluralize_grouped(budget.most(), "byte"),
            );
            return Some(Err(VolumeError::StorageFull {
                message: cmdr_fs::error_detail::ErrorDetail::at_path(
                    "the operation passed its byte budget while reading",
                    &self.source_path,
                ),
            }));
        }
        let StreamLength::Known(declared) = self.declared else {
            return chunk;
        };
        match chunk {
            Some(Ok(bytes)) => {
                self.delivered = self.delivered.saturating_add(bytes.len() as u64);
                if self.delivered > declared {
                    return Some(Err(self.length_broken(declared)));
                }
                Some(Ok(bytes))
            }
            None if self.delivered < declared => Some(Err(self.length_broken(declared))),
            other => other,
        }
    }

    fn length_broken(&self, declared: u64) -> VolumeError {
        log::warn!(
            target: "copy",
            "source_reads: {} declared {} and delivered {}{}; failing the file rather than landing it",
            cmdr_fs::log_private::LogPrivate::file_path(&self.source_path),
            pluralize_grouped(declared, "byte"),
            pluralize_grouped(self.delivered, "byte"),
            if self.delivered > declared { " and more" } else { "" },
        );
        VolumeError::SourceChanged(self.source_path.clone())
    }
}

impl VolumeReadStream for WatchedStream {
    fn reads_through(&self) -> Option<cmdr_fs::volume::LaneKey> {
        self.inner.reads_through()
    }

    fn next_chunk(&mut self) -> Pin<Box<dyn Future<Output = Option<Result<Vec<u8>, VolumeError>>> + Send + '_>> {
        Box::pin(async move {
            let chunk = tokio::select! {
                biased;
                () = fired(self.stop.as_ref()) => Some(Err(volume_outage::cancelled())),
                chunk = self.inner.next_chunk() => self.held_to_length(chunk),
            };
            if matches!(chunk, Some(Err(_))) {
                self.failed.store(true, Ordering::Release);
            }
            if let Some(stored) = self.inner.stored_progress() {
                self.stored_read.store(stored.read, Ordering::Release);
            }
            chunk
        })
    }

    /// The length the engine declared: a source of unknown length that a
    /// measuring pass counted is `Known` from here on, so a destination that
    /// asks the stream sees the same promise its `length` argument made.
    fn total_size(&self) -> StreamLength {
        match self.declared {
            StreamLength::Known(_) => self.declared,
            StreamLength::Unknown => self.inner.total_size(),
        }
    }

    fn stored_progress(&self) -> Option<StoredProgress> {
        self.inner.stored_progress()
    }

    fn bytes_read(&self) -> u64 {
        self.inner.bytes_read()
    }

    fn modified_at(&self) -> Option<std::time::SystemTime> {
        self.inner.modified_at()
    }

    fn metadata(&self, wanted: MetadataClasses) -> CarriedMetadata {
        self.inner.metadata(wanted)
    }

    fn metadata_outline(&self, wanted: MetadataClasses) -> CarriedMetadata {
        self.inner.metadata_outline(wanted)
    }

    fn stop_signal(&self) -> ScanStop {
        self.inner.stop_signal()
    }

    fn cancel_and_release(&mut self) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        self.inner.cancel_and_release()
    }
}
