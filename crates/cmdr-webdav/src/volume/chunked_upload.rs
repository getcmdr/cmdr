//! A big file onto a Nextcloud, in chunks: `MKCOL` an uploads collection,
//! `PUT` each chunk into it, then `MOVE` its `.file` onto the target, which
//! assembles them server-side. Where it lives and how a file splits:
//! `crate::chunking`. Why: `DETAILS.md` § "Chunked uploads (Nextcloud)".
//!
//! Each chunk is one of `writes.rs`'s streaming `PUT`s over a window of the
//! one source stream, so the size guard, the read-ahead, progress, and cancel
//! hold per chunk exactly as they do for a whole file. A source of unknown
//! length always goes this way, chunk after chunk until it ends, so a proxy's
//! cap on one request can't stop a big one. ❗ The target sees no
//! byte until the assembling `MOVE`, and every failure before it leaves the
//! target untouched and DELETEs the uploads collection (which cancels a v2
//! upload's backend write too).

use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::pluralize::pluralize_grouped;
use cmdr_fs::volume::{ScanStop, StreamLength, StreamWritten, VolumeError, VolumeReadStream};
use log::debug;
use reqwest::Method;

use super::WebdavVolume;
use super::mapping::href_name;
use super::unknown_length::{LengthNeeded, OnSent};
use super::writes::{PutFailure, UploadDates, size_mismatch};
use crate::chunking::{ChunkedUploads, chunks, open_ended_chunks};
use crate::errors::{Attempted, map_transport_error};
use crate::transport::{Depth, MUTATION_BUDGET, PropfindOutcome, WebdavClient, method};

/// The header naming the whole file's length on every chunk request, so v2
/// checks the account's quota up front (a 507 on the first chunk) rather than
/// at the assembling `MOVE`.
const OC_TOTAL_LENGTH: &str = "OC-Total-Length";

/// The number of an upload's first chunk.
const FIRST_CHUNK: u32 = 1;

/// The most the listing of an uploads collection holding one chunk may take up.
const MAX_CHUNK_LISTING: usize = 64 * 1024;

/// The slowest assembly the `MOVE`'s budget allows for, in bytes per second.
/// Assembling copies every chunk into the file, so a big file on a slow disk
/// can outlast [`MUTATION_BUDGET`]; past that, the budget grows with the size.
const SLOWEST_ASSEMBLY: u64 = 10 * 1024 * 1024;

/// Every uploads collection this process started, for a cell to ask the
/// server whether each is gone: Nextcloud refuses to list the uploads home
/// ("Listing members of this collection is disabled"), so naming them is the
/// only way to look. Process-wide is enough: nextest runs each cell alone.
#[cfg(test)]
pub(super) static STARTED: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

/// The assembling `MOVE`'s budget for a file of `size` bytes.
fn assembly_budget(size: u64) -> Duration {
    MUTATION_BUDGET.max(Duration::from_secs(size / SLOWEST_ASSEMBLY))
}

/// `request` with the whole file's length on it, when there is one to say.
fn with_total(request: reqwest::RequestBuilder, length: StreamLength) -> reqwest::RequestBuilder {
    match length {
        StreamLength::Known(size) => request.header(OC_TOTAL_LENGTH, size),
        StreamLength::Unknown => request,
    }
}

impl WebdavVolume {
    /// Uploads `stream` to `target` through `uploads`: exactly `length` bytes of
    /// it when that's known, to its end when it isn't. Returns what
    /// `put_streaming` does, and like it removes whatever a failure left behind.
    #[allow(
        clippy::too_many_arguments,
        reason = "put_streaming's arguments, plus where and which dates"
    )]
    pub(super) async fn upload_in_chunks(
        &self,
        client: &Arc<WebdavClient>,
        uploads: &ChunkedUploads,
        target: &str,
        length: StreamLength,
        stream: Box<dyn VolumeReadStream>,
        dates: &UploadDates,
        on_sent: OnSent<'_>,
    ) -> Result<StreamWritten, VolumeError> {
        let source = SharedSource::new(stream);
        // An upload with no chunk in it has nothing to assemble, so an empty
        // source is the plain empty `PUT` its length now says it is.
        if length == StreamLength::Unknown && !self.ticking(source.has_more(), 0, on_sent).await?? {
            let nothing = Box::new(source.window(0));
            return self
                .put_whole(client, target, StreamLength::Known(0), nothing, dates, on_sent)
                .await;
        }
        let id = format!("cmdr-{}", uuid::Uuid::new_v4().simple());
        #[cfg(test)]
        STARTED
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(id.clone());
        let destination = uploads.destination(target);
        debug!(
            "WebdavVolume::write_from_stream: {target} in chunks via uploads/{id}",
            target = LogPrivate::file_path(&target)
        );
        let mkcol = client
            .request(method("MKCOL"), uploads.session(&id))
            .header("Destination", destination.as_str())
            .timeout(MUTATION_BUDGET);
        self.send_for_upload(client, mkcol, target, length).await?;

        let sent = match self
            .send_chunks(client, uploads, &id, target, length, &source, on_sent)
            .await
        {
            Ok(sent) => sent,
            Err(failure) => {
                self.abandon(client, uploads, &id).await;
                // A source that ran dry is the WHOLE file's short count, not
                // this chunk's.
                return Err(match (length, source.ran_dry().await) {
                    (StreamLength::Known(size), Some(pulled)) => size_mismatch(target, pulled, size),
                    _ => failure.settle(target, self.volume_id()).await,
                });
            }
        };
        // ❗ The windows took exactly `size`; a source with bytes left over
        // promised less than it holds, and assembling would keep a prefix.
        if let StreamLength::Known(size) = length
            && let Err(e) = source.ensure_drained(target, size).await
        {
            self.abandon(client, uploads, &id).await;
            return Err(e);
        }

        let assemble = dates.on(with_total(
            client
                .request(method("MOVE"), uploads.assembled(&id))
                .header("Destination", destination.as_str()),
            length,
        )
        .timeout(assembly_budget(sent)));
        let assembled = match self.send_for_upload(client, assemble, target, length).await {
            // The server deletes the uploads collection itself once it's in place.
            Ok(response) => response,
            Err(e) => {
                self.abandon(client, uploads, &id).await;
                // Whatever a half-done assembly may have left at the target.
                self.remove_best_effort(target).await;
                return Err(e);
            }
        };
        if length == StreamLength::Unknown
            && let Err(e) = self.confirm_stored(client, target, sent, on_sent).await
        {
            self.remove_best_effort(target).await;
            return Err(e);
        }
        Ok(dates.written(sent, dates.judge(&assembled, target)))
    }

    /// Sends a request of the upload's own that carries no bytes: its `MKCOL`, or
    /// its assembling `MOVE`. ❗ A refusal may be about the missing length here
    /// too, as a chunk's may: when a hand-off lost the chunks' bodies, a
    /// Nextcloud on S3 takes each empty chunk and only refuses the `MOVE`.
    async fn send_for_upload(
        &self,
        client: &WebdavClient,
        request: reqwest::RequestBuilder,
        target: &str,
        length: StreamLength,
    ) -> Result<reqwest::Response, VolumeError> {
        let response = client
            .send(request)
            .await
            .map_err(|e| map_transport_error(&e, self.volume_id(), target))?;
        if response.status().is_success() {
            Ok(response)
        } else {
            Err(self.refused_upload(target, length, &response))
        }
    }

    /// `PUT`s `source` into upload `id`, chunk after chunk. Returns the bytes
    /// sent; ❗ cleans up nothing, the collection being the caller's.
    #[allow(
        clippy::too_many_arguments,
        reason = "upload_in_chunks' arguments, plus the upload they go into"
    )]
    async fn send_chunks(
        &self,
        client: &Arc<WebdavClient>,
        uploads: &ChunkedUploads,
        id: &str,
        target: &str,
        length: StreamLength,
        source: &SharedSource,
        on_sent: OnSent<'_>,
    ) -> Result<u64, PutFailure> {
        let preferred = self.upload_chunk_size();
        let plan: Box<dyn Iterator<Item = (u32, u64)> + Send> = match length {
            StreamLength::Known(size) => Box::new(chunks(size, preferred)),
            StreamLength::Unknown => Box::new(open_ended_chunks(preferred)),
        };
        let mut sent = 0;
        for (number, len) in plan {
            if length == StreamLength::Unknown {
                // ❗ Asked between chunks, with no request open: a source that
                // ends on a chunk's boundary would otherwise cost an empty chunk,
                // and a pause here leaves no body silent.
                let more = self.ticking(source.has_more(), sent, on_sent).await;
                if !more.flatten().map_err(PutFailure::Refused)? {
                    break;
                }
                if number > self.upload_chunk_limit() {
                    // Past what chunks of this size can hold. With the length
                    // known, `chunks` makes them longer. ❌ Not `length_required`:
                    // the server is fine with every file short of that.
                    return Err(PutFailure::Refused(VolumeError::LengthRequired(target.to_string())));
                }
                if number == FIRST_CHUNK + 1 {
                    self.confirm_first_chunk(client, uploads, id, target, sent, on_sent)
                        .await
                        .map_err(PutFailure::Refused)?;
                }
            }
            let request = with_total(
                client
                    .request(Method::PUT, uploads.chunk(id, number))
                    .header("Destination", uploads.destination(target).as_str()),
                length,
            );
            let chunk = match length {
                StreamLength::Known(_) => StreamLength::Known(len),
                StreamLength::Unknown => StreamLength::Unknown,
            };
            let window = Box::new(source.window(len));
            let progress = |done: u64| on_sent(sent + done);
            sent += self
                .stream_put(client, request, target, chunk, window, &progress)
                .await?
                .sent;
        }
        Ok(sent)
    }

    /// Asks the server how long the first chunk of upload `id` is, after a 2xx to
    /// the `sent` bytes of it that named no length: a hand-off that loses contents
    /// then costs one chunk, ❌ not the whole file. `Err` only for another length.
    ///
    /// ❗ No length to read isn't a verdict, whatever the reason: the upload carries
    /// on, and [`Self::confirm_stored`] decides at the end. It has to look then
    /// anyway, since a later chunk can be cut short too.
    async fn confirm_first_chunk(
        &self,
        client: &WebdavClient,
        uploads: &ChunkedUploads,
        id: &str,
        target: &str,
        sent: u64,
        on_sent: OnSent<'_>,
    ) -> Result<(), VolumeError> {
        match self
            .ticking(first_chunk_length(client, uploads, id), sent, on_sent)
            .await?
        {
            Some(stored) if stored != sent => {
                log::warn!(
                    target: "volume",
                    "WebdavVolume::write_from_stream: {target}: the first chunk was {sent}, and the server lists {stored}",
                    sent = pluralize_grouped(sent, "byte"),
                    stored = pluralize_grouped(stored, "byte"),
                    target = LogPrivate::file_path(&target)
                );
                Err(self.length_required(target, LengthNeeded::StoredOtherwise))
            }
            Some(_) => Ok(()),
            None => {
                debug!(
                    "WebdavVolume: no length to read for the first chunk of upload {id}, so the assembled file decides"
                );
                Ok(())
            }
        }
    }

    /// DELETEs upload `id`'s collection, chunks and all, saying nothing if
    /// that fails: the error that got us here is the one worth reporting, and
    /// the server expires an abandoned upload on its own after a day.
    ///
    /// ❗ A cancel drops the chunk PUT in flight, and the server may still be
    /// reading it, holding the collection's lock: Nextcloud then refuses this
    /// DELETE (403) and the chunks stay for that day (2 in 25 cancels on
    /// `nextcloud:35.0.0-apache` under load, 2026-10-29, read from its access log).
    /// So one DELETE goes now, and a refused one goes again in the background
    /// ([`retry_abandon`]), so the cancel answers at once. The id is a fresh
    /// uuid, so a late DELETE can only ever take our own upload.
    async fn abandon(&self, client: &Arc<WebdavClient>, uploads: &ChunkedUploads, id: &str) {
        let session = uploads.session(id);
        if self.delete_upload(client, &session, id).await == Abandoned::Gone {
            return;
        }
        let (volume, client, id) = (self.twin(), Arc::clone(client), id.to_string());
        self.inner.host.runtime().spawn(async move {
            let delete_again = || {
                let (volume, client, session, id) = (volume.twin(), Arc::clone(&client), session.clone(), id.clone());
                async move { volume.delete_upload(&client, &session, &id).await }
            };
            if !retry_abandon(delete_again).await {
                debug!("WebdavVolume: the server kept refusing to drop upload {id}; it expires it in a day");
            }
        });
    }

    /// One DELETE of an uploads collection, and whether it's gone now.
    async fn delete_upload(&self, client: &WebdavClient, session: &url::Url, id: &str) -> Abandoned {
        let request = client.request(Method::DELETE, session.clone()).timeout(MUTATION_BUDGET);
        match self.send(client, request, id, Attempted::Reaching).await {
            Ok(_) | Err(VolumeError::NotFound(_)) => Abandoned::Gone,
            Err(_) => Abandoned::Refused,
        }
    }
}

/// How long the server says the first chunk of upload `id` is, if it says.
///
/// ❗ The COLLECTION is listed, ❌ not the chunk asked for by name: with chunking
/// v2 on S3 a chunk is only in that listing, named by its number (`1`, sent as
/// `00001`), and a `Depth: 0` on either name is a 404. `DETAILS.md` § "Chunked
/// uploads (Nextcloud)".
pub(super) async fn first_chunk_length(client: &WebdavClient, uploads: &ChunkedUploads, id: &str) -> Option<u64> {
    let listing = client.propfind_within(uploads.session(id), Depth::One, MAX_CHUNK_LISTING);
    let Ok(PropfindOutcome::Entries(entries)) = listing.await else {
        return None;
    };
    entries
        .iter()
        .find(|entry| !entry.is_collection && href_name(&entry.href).parse() == Ok(FIRST_CHUNK))
        .and_then(|entry| entry.size)
}

/// What one abandoning DELETE got back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Abandoned {
    /// The collection is gone: deleted now, or already.
    Gone,
    /// Still there: locked by a chunk the server is finishing, or not reached.
    Refused,
}

/// The waits before each retry of a refused abandon: the server finishes
/// reading a cut-off chunk within a moment, and past these the server's own
/// expiry takes over.
pub(super) const ABANDON_RETRIES: [Duration; 4] = [
    Duration::from_millis(250),
    Duration::from_millis(500),
    Duration::from_secs(1),
    Duration::from_secs(2),
];

/// Tries `delete` again after each of [`ABANDON_RETRIES`], until one answers
/// [`Abandoned::Gone`]. Whether the collection went.
pub(super) async fn retry_abandon<F, Fut>(mut delete: F) -> bool
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Abandoned>,
{
    for wait in ABANDON_RETRIES {
        tokio::time::sleep(wait).await;
        if delete().await == Abandoned::Gone {
            return true;
        }
    }
    false
}

/// The one source stream every chunk's window reads from, and what it has
/// yielded so far.
struct Source {
    stream: Box<dyn VolumeReadStream>,
    /// Bytes pulled out of the source that the window being read had no room
    /// for: a source piece rarely ends on a chunk boundary.
    carry: Vec<u8>,
    /// Bytes pulled out of the source so far.
    pulled: u64,
    /// Whether the source ended while a window, or `has_more`, still wanted
    /// bytes.
    ran_dry: bool,
}

/// The source behind every window. ❗ One window reads at a time (chunks go
/// up one after another), so the lock is never contended; it's what lets each
/// window own its reference for the `'static` body a request needs.
#[derive(Clone)]
struct SharedSource {
    source: Arc<tokio::sync::Mutex<Source>>,
    /// The source's Cancel and pause, which every window hands on (a wrapper
    /// stream forwards its inner stream's answer): the chunk's `PUT` notes a
    /// body the pause left silent by it.
    pause: ScanStop,
}

impl SharedSource {
    fn new(stream: Box<dyn VolumeReadStream>) -> Self {
        Self {
            pause: stream.stop_signal(),
            source: Arc::new(tokio::sync::Mutex::new(Source {
                stream,
                carry: Vec::new(),
                pulled: 0,
                ran_dry: false,
            })),
        }
    }

    /// The next `len` bytes of the source, as a stream of their own.
    fn window(&self, len: u64) -> Window {
        Window {
            source: self.clone(),
            left: len,
            read: 0,
        }
    }

    /// Whether the source has another byte to give, pulling a piece to find
    /// out when none is in hand.
    async fn has_more(&self) -> Result<bool, VolumeError> {
        let mut source = self.source.lock().await;
        while source.carry.is_empty() {
            // ❗ Never asked past its end: a stream needn't answer twice.
            if source.ran_dry {
                return Ok(false);
            }
            match source.stream.next_chunk().await {
                None => source.ran_dry = true,
                Some(Ok(piece)) => {
                    source.pulled += piece.len() as u64;
                    source.carry = piece;
                }
                Some(Err(e)) => return Err(e),
            }
        }
        Ok(true)
    }

    /// The bytes the source yielded in all, if it ended before a window was
    /// full.
    async fn ran_dry(&self) -> Option<u64> {
        let source = self.source.lock().await;
        source.ran_dry.then_some(source.pulled)
    }

    /// `Ok` when the source has nothing past the `size` bytes the windows took.
    async fn ensure_drained(&self, target: &str, size: u64) -> Result<(), VolumeError> {
        let mut source = self.source.lock().await;
        let mut extra = source.carry.len() as u64;
        while extra == 0 {
            match source.stream.next_chunk().await {
                None => return Ok(()),
                Some(Ok(piece)) => extra = piece.len() as u64,
                Some(Err(e)) => return Err(e),
            }
        }
        Err(size_mismatch(target, size + extra, size))
    }
}

/// A window onto the shared source: at most `left` more bytes, then the end.
struct Window {
    source: SharedSource,
    left: u64,
    read: u64,
}

impl VolumeReadStream for Window {
    fn next_chunk(&mut self) -> Pin<Box<dyn Future<Output = Option<Result<Vec<u8>, VolumeError>>> + Send + '_>> {
        Box::pin(async move {
            // ❗ Checked before the lock: a full window answers the end without
            // touching the source, which the next window reads on from.
            if self.left == 0 {
                return None;
            }
            let mut source = self.source.source.lock().await;
            let mut piece = if source.carry.is_empty() {
                match source.stream.next_chunk().await {
                    None => {
                        source.ran_dry = true;
                        return None;
                    }
                    Some(Err(e)) => return Some(Err(e)),
                    Some(Ok(piece)) => {
                        source.pulled += piece.len() as u64;
                        piece
                    }
                }
            } else {
                std::mem::take(&mut source.carry)
            };
            let room = usize::try_from(self.left).unwrap_or(usize::MAX);
            if piece.len() > room {
                source.carry = piece.split_off(room);
            }
            self.left -= piece.len() as u64;
            self.read += piece.len() as u64;
            Some(Ok(piece))
        })
    }

    fn total_size(&self) -> StreamLength {
        StreamLength::Known(self.read + self.left)
    }

    fn bytes_read(&self) -> u64 {
        self.read
    }

    /// None: the dates ride the assembling `MOVE`, never a chunk.
    fn modified_at(&self) -> Option<std::time::SystemTime> {
        None
    }

    fn stop_signal(&self) -> ScanStop {
        self.source.pause.clone()
    }
}

#[cfg(test)]
#[path = "chunked_upload_test.rs"]
mod chunked_upload_test;
