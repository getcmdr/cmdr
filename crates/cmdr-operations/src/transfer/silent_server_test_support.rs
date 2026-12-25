//! A server that stops answering while its session still reads connected: the
//! NAS whose disks can't keep up (#2119), where [`OutageVolume`](super::outage_volume_test_support::OutageVolume)
//! plays the one whose session is gone.
//!
//! While it's silent every call waits [`ANSWER_TIMEOUT`] and fails, the way an
//! SMB request does, and the session never changes. The silence ends by itself.
//! ❗ All of it runs on tokio's clock, so a cell is a `start_paused` test and a
//! ten-minute silence takes no time.
//!
//! A test says where the silence falls: in the middle of the nth write, or
//! around the nth write or rename, before the server performed it or after (the
//! answer that got lost). [`SilentServer::break_every_write_after`] is the file
//! that itself breaks the connection: the session is rebuilt at once, and the
//! next write breaks it again.

use std::future::Future;
use std::ops::ControlFlow;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::entry::FileEntry;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::volume::{
    BackendKind, ConnectionState, InMemoryVolume, LaneKey, ListingProgress, SourceVersion, StreamLength,
    StreamWriteProgress, StreamWritten, VolumeError, VolumeReadStream, WriteMode,
};
use tokio::time::Instant;

type Fut<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// How long a call waits for its answer (smb2's own deadline).
pub(crate) const ANSWER_TIMEOUT: Duration = Duration::from_secs(30);

/// Where, around a call, the server falls silent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Falls {
    /// The call never took effect.
    BeforeTheCall,
    /// The server did it, and only its answer is missing.
    AfterTheCall,
}

struct Armed {
    /// Which call it falls at, 0-based.
    nth: usize,
    silence: Duration,
    falls: Falls,
}

struct Shared {
    silent_until: Mutex<Option<Instant>>,
    /// How many calls went out to the server.
    calls: AtomicUsize,
    generation: AtomicU64,
}

impl Shared {
    fn fall_silent_for(&self, silence: Duration) {
        *self.silent_until.lock_ignore_poison() = Some(Instant::now() + silence);
    }

    /// Waits for the server's answer: at once, late, or never.
    async fn answers(&self) -> Result<(), VolumeError> {
        let silent_until = *self.silent_until.lock_ignore_poison();
        let gives_up_at = Instant::now() + ANSWER_TIMEOUT;
        match silent_until {
            Some(until) if until > gives_up_at => {
                tokio::time::sleep_until(gives_up_at).await;
                Err(VolumeError::ConnectionTimeout("no answer".into()))
            }
            Some(until) => {
                tokio::time::sleep_until(until).await;
                Ok(())
            }
            None => Ok(()),
        }
    }

    async fn ask(&self) -> Result<(), VolumeError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.answers().await
    }
}

pub(crate) struct SilentServer {
    pub(crate) inner: Arc<InMemoryVolume>,
    kind: BackendKind,
    lane: String,
    shared: Arc<Shared>,
    at_write: Mutex<Option<Armed>>,
    at_rename: Mutex<Option<Armed>>,
    /// Each write goes this many bytes further than the one before, then the
    /// server falls silent for this long.
    creep: Mutex<Option<(u64, Duration)>>,
    break_after: Mutex<Option<(String, u64)>>,
    refuse_writes: Mutex<Option<VolumeError>>,
    single_shot: AtomicBool,
    /// The write the server gets to late: which one, and how long it's silent first.
    late_write: Mutex<Option<(usize, Duration)>>,
    /// How many more opens for reading meet a file somebody still holds.
    held_open: AtomicUsize,
    /// What turns up at a name right as the next write arrives.
    turns_up: Mutex<Option<(AppPathBuf, Vec<u8>)>>,
    mid_read: Mutex<Option<(u64, Duration)>>,
    writes: AtomicUsize,
    /// Writes that got through to where [`Self::creep_forward`] stops them.
    crept: AtomicU64,
    renames: AtomicUsize,
}

impl SilentServer {
    pub(crate) fn new(kind: BackendKind, lane: &str, inner: InMemoryVolume) -> Arc<Self> {
        Arc::new(Self {
            inner: Arc::new(inner.with_space_info(1_000_000_000, 1_000_000_000)),
            kind,
            lane: lane.to_owned(),
            shared: Arc::new(Shared {
                silent_until: Mutex::new(None),
                calls: AtomicUsize::new(0),
                generation: AtomicU64::new(0),
            }),
            at_write: Mutex::new(None),
            at_rename: Mutex::new(None),
            creep: Mutex::new(None),
            break_after: Mutex::new(None),
            refuse_writes: Mutex::new(None),
            single_shot: AtomicBool::new(false),
            late_write: Mutex::new(None),
            held_open: AtomicUsize::new(0),
            turns_up: Mutex::new(None),
            mid_read: Mutex::new(None),
            writes: AtomicUsize::new(0),
            crept: AtomicU64::new(0),
            renames: AtomicUsize::new(0),
        })
    }

    pub(crate) fn fall_silent_for(&self, silence: Duration) {
        self.shared.fall_silent_for(silence);
    }

    pub(crate) fn fall_silent_at_write(&self, nth: usize, silence: Duration, falls: Falls) {
        *self.at_write.lock_ignore_poison() = Some(Armed { nth, silence, falls });
    }

    pub(crate) fn fall_silent_at_rename(&self, nth: usize, silence: Duration, falls: Falls) {
        *self.at_rename.lock_ignore_poison() = Some(Armed { nth, silence, falls });
    }

    /// The nth write goes unanswered through `silence`, and the server performs it as the next write
    /// arrives, so every look in between finds nothing.
    pub(crate) fn finish_a_write_late(&self, nth: usize, silence: Duration) {
        *self.late_write.lock_ignore_poison() = Some((nth, silence));
    }

    /// The next `opens` for reading answer "in use": a session Cmdr gave up on still has the file.
    pub(crate) fn hold_open_for(&self, opens: usize) {
        self.held_open.store(opens, Ordering::SeqCst);
    }

    /// Whoever saves at the name of the write that's late does so before the server gets to it.
    pub(crate) fn save_before_the_late_write(&self, content: &[u8]) {
        if let Some((_, bytes)) = self.turns_up.lock_ignore_poison().as_mut() {
            *bytes = content.to_vec();
        }
    }

    /// The next file read here stops `bytes` in.
    pub(crate) fn fall_silent_mid_read(&self, bytes: u64, silence: Duration) {
        *self.mid_read.lock_ignore_poison() = Some((bytes, silence));
    }

    /// The first write gets `step` bytes in, the next `step` bytes further, and
    /// so on, the server falling silent for `silence` each time.
    pub(crate) fn creep_forward(&self, step: u64, silence: Duration) {
        *self.creep.lock_ignore_poison() = Some((step, silence));
    }

    /// Every write of a file named `name…` breaks the connection `bytes` in, and
    /// the session is back at once.
    pub(crate) fn break_every_write_after(&self, name: &str, bytes: u64) {
        *self.break_after.lock_ignore_poison() = Some((name.to_owned(), bytes));
    }

    pub(crate) fn refuse_writes_with(&self, error: VolumeError) {
        *self.refuse_writes.lock_ignore_poison() = Some(error);
    }

    /// Every write goes to its final name in one frame (SMB's small file).
    pub(crate) fn write_in_one_shot(&self) {
        self.single_shot.store(true, Ordering::SeqCst);
    }

    pub(crate) fn writes(&self) -> usize {
        self.writes.load(Ordering::SeqCst)
    }

    pub(crate) fn calls(&self) -> usize {
        self.shared.calls.load(Ordering::SeqCst)
    }

    fn armed(slot: &Mutex<Option<Armed>>, nth: usize) -> Option<(Duration, Falls)> {
        let mut slot = slot.lock_ignore_poison();
        slot.take_if(|armed| armed.nth == nth)
            .map(|armed| (armed.silence, armed.falls))
    }

    /// `stream` off this server, armed with the next mid-read silence.
    fn read_here(&self, stream: Box<dyn VolumeReadStream>) -> Box<dyn VolumeReadStream> {
        let (after, by) = match self.mid_read.lock_ignore_poison().take() {
            Some((after, silence)) => (after, Some(CutBy::Silence(silence))),
            None => (u64::MAX, None),
        };
        Box::new(CutStream {
            inner: stream,
            shared: Arc::clone(&self.shared),
            after,
            delivered: 0,
            held: Vec::new(),
            by,
        })
    }

    /// `stream`, cut off after `after` bytes: by a silence, or by a session
    /// that breaks and is rebuilt at once.
    fn cut(&self, stream: Box<dyn VolumeReadStream>, after: u64, by: CutBy) -> Box<dyn VolumeReadStream> {
        Box::new(CutStream {
            inner: stream,
            shared: Arc::clone(&self.shared),
            after,
            delivered: 0,
            held: Vec::new(),
            by: Some(by),
        })
    }
}

/// The most a stream through here hands over at once, whatever the inner one's
/// chunks are, so a cut falls where the test puts it.
const CHUNK: usize = 64 * 1024;

enum CutBy {
    Silence(Duration),
    BrokenSession,
}

struct CutStream {
    inner: Box<dyn VolumeReadStream>,
    shared: Arc<Shared>,
    after: u64,
    delivered: u64,
    /// What the inner stream handed over beyond one [`CHUNK`].
    held: Vec<u8>,
    by: Option<CutBy>,
}

impl VolumeReadStream for CutStream {
    fn next_chunk(&mut self) -> Fut<'_, Option<Result<Vec<u8>, VolumeError>>> {
        Box::pin(async move {
            if self.delivered >= self.after {
                match self.by.take() {
                    Some(CutBy::Silence(silence)) => self.shared.fall_silent_for(silence),
                    Some(CutBy::BrokenSession) => {
                        self.shared.generation.fetch_add(1, Ordering::SeqCst);
                        return Some(Err(VolumeError::DeviceDisconnected("the session broke".into())));
                    }
                    None => {}
                }
            }
            if let Err(error) = self.shared.answers().await {
                return Some(Err(error));
            }
            if self.held.is_empty() {
                match self.inner.next_chunk().await {
                    Some(Ok(bytes)) => self.held = bytes,
                    ended => return ended,
                }
            }
            let rest = self.held.split_off(self.held.len().min(CHUNK));
            let chunk = std::mem::replace(&mut self.held, rest);
            self.delivered += chunk.len() as u64;
            Some(Ok(chunk))
        })
    }
    fn total_size(&self) -> StreamLength {
        self.inner.total_size()
    }
    fn bytes_read(&self) -> u64 {
        self.inner.bytes_read()
    }
    fn modified_at(&self) -> Option<std::time::SystemTime> {
        self.inner.modified_at()
    }
    fn source_version(&self) -> Option<SourceVersion> {
        self.inner.source_version()
    }
}

crate::forward_volume_methods!(impl Volume for SilentServer, inner => every_other_method {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn lane_key(&self) -> LaneKey {
        LaneKey::new(self.lane.clone())
    }
    fn backend_kind(&self) -> BackendKind {
        self.kind
    }
    fn connection_state(&self) -> Option<ConnectionState> {
        (self.kind != BackendKind::Mtp).then_some(ConnectionState::Direct)
    }
    fn connection_generation(&self) -> Option<u64> {
        Some(self.shared.generation.load(Ordering::SeqCst))
    }
    fn write_is_single_shot(&self, _length: StreamLength) -> Fut<'_, bool> {
        Box::pin(async { self.single_shot.load(Ordering::SeqCst) })
    }
    fn list_directory<'a>(
        &'a self,
        path: &'a AppPath,
        on_progress: Option<&'a (dyn Fn(ListingProgress) + Sync)>,
    ) -> Fut<'a, Result<Vec<FileEntry>, VolumeError>> {
        Box::pin(async move {
            self.shared.ask().await?;
            self.inner.list_directory(path, on_progress).await
        })
    }
    fn get_metadata<'a>(&'a self, path: &'a AppPath) -> Fut<'a, Result<FileEntry, VolumeError>> {
        Box::pin(async move {
            self.shared.ask().await?;
            self.inner.get_metadata(path).await
        })
    }
    fn is_directory<'a>(&'a self, path: &'a AppPath) -> Fut<'a, Result<bool, VolumeError>> {
        Box::pin(async move {
            self.shared.ask().await?;
            self.inner.is_directory(path).await
        })
    }
    fn exists<'a>(&'a self, path: &'a AppPath) -> Fut<'a, bool> {
        Box::pin(async move { self.shared.ask().await.is_ok() && self.inner.exists(path).await })
    }
    fn create_file<'a>(&'a self, path: &'a AppPath, content: &'a [u8]) -> Fut<'a, Result<(), VolumeError>> {
        Box::pin(async move {
            self.shared.ask().await?;
            self.inner.create_file(path, content).await
        })
    }
    fn create_directory<'a>(&'a self, path: &'a AppPath) -> Fut<'a, Result<(), VolumeError>> {
        Box::pin(async move {
            self.shared.ask().await?;
            self.inner.create_directory(path).await
        })
    }
    fn delete<'a>(&'a self, path: &'a AppPath) -> Fut<'a, Result<(), VolumeError>> {
        Box::pin(async move {
            self.shared.ask().await?;
            self.inner.delete(path).await
        })
    }
    fn rename<'a>(&'a self, from: &'a AppPath, to: &'a AppPath, force: bool) -> Fut<'a, Result<(), VolumeError>> {
        Box::pin(async move {
            let nth = self.renames.fetch_add(1, Ordering::SeqCst);
            if let Some((silence, falls)) = Self::armed(&self.at_rename, nth) {
                if falls == Falls::AfterTheCall {
                    self.inner.rename(from, to, force).await?;
                }
                self.fall_silent_for(silence);
                self.shared.ask().await?;
                return match falls {
                    Falls::AfterTheCall => Ok(()),
                    Falls::BeforeTheCall => self.inner.rename(from, to, force).await,
                };
            }
            self.shared.ask().await?;
            self.inner.rename(from, to, force).await
        })
    }
    fn open_read_stream<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Fut<'a, Result<Box<dyn VolumeReadStream>, VolumeError>> {
        Box::pin(async move {
            self.shared.ask().await?;
            let held = |left: usize| left.checked_sub(1);
            if self.held_open.try_update(Ordering::SeqCst, Ordering::SeqCst, held).is_ok() {
                return Err(VolumeError::FileInUse(path.wire().into_owned()));
            }
            Ok(self.read_here(self.inner.open_read_stream(path).await?))
        })
    }
    fn open_read_stream_with_hint<'a>(
        &'a self,
        path: &'a AppPath,
        _size: Option<u64>,
    ) -> Fut<'a, Result<Box<dyn VolumeReadStream>, VolumeError>> {
        self.open_read_stream(path)
    }
    fn open_read_stream_for_copy<'a>(
        &'a self,
        path: &'a AppPath,
        _size: Option<u64>,
        _ask: cmdr_fs::metadata::MetadataAsk,
    ) -> Fut<'a, Result<Box<dyn VolumeReadStream>, VolumeError>> {
        self.open_read_stream(path)
    }
    fn resume_read_stream<'a>(
        &'a self,
        path: &'a AppPath,
        version: &'a SourceVersion,
        offset: u64,
    ) -> Fut<'a, Result<Box<dyn VolumeReadStream>, VolumeError>> {
        Box::pin(async move {
            self.shared.ask().await?;
            Ok(self.read_here(self.inner.resume_read_stream(path, version, offset).await?))
        })
    }
    fn continue_write_from_stream<'a>(
        &'a self,
        target: &'a AppPath,
        at: u64,
        length: StreamLength,
        stream: Box<dyn VolumeReadStream>,
        on_progress: &'a (dyn Fn(StreamWriteProgress) -> ControlFlow<()> + Sync),
    ) -> Fut<'a, Result<StreamWritten, VolumeError>> {
        Box::pin(async move {
            self.writes.fetch_add(1, Ordering::SeqCst);
            // As SMB does: the first chunk it queues is reported with the count it
            // starts from, before the server has answered anything.
            if on_progress(StreamWriteProgress::new(at, length)).is_break() {
                return Err(VolumeError::Cancelled("stopped".into()));
            }
            self.shared.ask().await?;
            let creep = *self.creep.lock_ignore_poison();
            let stream = match creep {
                Some((step, silence)) => self.cut(stream, step, CutBy::Silence(silence)),
                None => stream,
            };
            self.inner
                .continue_write_from_stream(target, at, length, stream, on_progress)
                .await
        })
    }
    fn write_from_stream<'a>(
        &'a self,
        dest: &'a AppPath,
        mode: WriteMode,
        length: StreamLength,
        stream: Box<dyn VolumeReadStream>,
        on_progress: &'a (dyn Fn(StreamWriteProgress) -> ControlFlow<()> + Sync),
    ) -> Fut<'a, Result<StreamWritten, VolumeError>> {
        Box::pin(async move {
            let nth = self.writes.fetch_add(1, Ordering::SeqCst);
            let turned_up = self.turns_up.lock_ignore_poison().take();
            if let Some((path, bytes)) = turned_up {
                self.inner.create_file(&path, &bytes).await?;
            }
            let late = self.late_write.lock_ignore_poison().take_if(|(late, _)| *late == nth);
            if let Some((_, silence)) = late {
                let (mut stream, mut bytes) = (stream, Vec::new());
                while let Some(chunk) = stream.next_chunk().await {
                    bytes.extend_from_slice(&chunk?);
                }
                *self.turns_up.lock_ignore_poison() = Some((dest.to_owned(), bytes));
                self.fall_silent_for(silence);
                self.shared.ask().await?;
                return Err(VolumeError::ConnectionTimeout("no answer".into()));
            }
            let armed = Self::armed(&self.at_write, nth);
            if !matches!(armed, Some((_, Falls::AfterTheCall))) {
                if let Some((silence, _)) = armed {
                    self.fall_silent_for(silence);
                }
                self.shared.ask().await?;
            }
            if let Some(refusal) = self.refuse_writes.lock_ignore_poison().clone() {
                return Err(refusal);
            }
            let name = dest.names().next_back().unwrap_or_default();
            let breaks = self.break_after.lock_ignore_poison().clone();
            let creep = *self.creep.lock_ignore_poison();
            let stream = match (creep, breaks) {
                (Some((step, silence)), _) => {
                    let further = self.crept.fetch_add(1, Ordering::SeqCst) + 1;
                    self.cut(stream, step * further, CutBy::Silence(silence))
                }
                (_, Some((broken, after))) if name.starts_with(broken.as_str()) => {
                    self.cut(stream, after, CutBy::BrokenSession)
                }
                _ => stream,
            };
            let written = self
                .inner
                .write_from_stream(dest, mode, length, stream, on_progress)
                .await?;
            if let Some((silence, _)) = armed {
                self.fall_silent_for(silence);
                self.shared.ask().await?;
            }
            Ok(written)
        })
    }
});
