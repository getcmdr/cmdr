//! A volume the content comparison's tests script: whole files held in memory,
//! read back in chosen chunk sizes, failing partway, declaring a length of
//! their own, or never answering, with every read counted so a test can say
//! how many were live at once.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use crate::app_path::{AppPath, AppPathBuf};
use crate::entry::FileEntry;
use crate::ignore_poison::IgnorePoison;
use crate::volume::{BackendKind, ListingProgress, StreamLength, Volume, VolumeError, VolumeReadStream};

/// The app path spelled `text`.
pub(super) fn path(text: &str) -> AppPathBuf {
    AppPathBuf::from_text(text).expect("a test path")
}

/// What a scripted read does.
#[derive(Default, Clone)]
pub(super) struct ReadScript {
    /// Chunk sizes, used in turn and then repeated; empty means the whole file at once.
    pub(super) chunks: Vec<usize>,
    /// Fail the read once this many bytes have been handed out.
    pub(super) fail_after: Option<usize>,
    /// The length the stream declares instead of the file's own.
    pub(super) declares: Option<StreamLength>,
    /// The open never answers.
    pub(super) silent: bool,
}

/// Counters a test reads back. Shared between two volumes that stand for one
/// device, so "live at once" counts across both.
#[derive(Default)]
pub(super) struct Seen {
    pub(super) chunks_read: AtomicUsize,
    pub(super) streams_opened: AtomicUsize,
    pub(super) streams_released: AtomicUsize,
    pub(super) range_reads: AtomicUsize,
    /// Streams open plus positioned reads in flight, right now.
    pub(super) live: AtomicUsize,
    pub(super) most_live: AtomicUsize,
}

impl Seen {
    fn enter(&self) {
        let now = self.live.fetch_add(1, Ordering::SeqCst) + 1;
        self.most_live.fetch_max(now, Ordering::SeqCst);
    }

    fn leave(&self) {
        self.live.fetch_sub(1, Ordering::SeqCst);
    }
}

pub(super) struct ScriptedVolume {
    root: AppPathBuf,
    backend: BackendKind,
    ops: usize,
    /// Whether `read_range` answers (else `NotSupported`, like an archive).
    ranges: bool,
    /// Whether `open_read_stream_at_offset` answers (else `NotSupported`, like
    /// the local disk).
    offsets: bool,
    files: HashMap<String, Vec<u8>>,
    reads: HashMap<String, ReadScript>,
    pub(super) seen: Arc<Seen>,
    /// Every positioned read's `(offset, len)`, in order.
    pub(super) range_log: Mutex<Vec<(u64, usize)>>,
}

impl ScriptedVolume {
    pub(super) fn new() -> Self {
        Self {
            root: path("/"),
            backend: BackendKind::Local,
            ops: 32,
            ranges: true,
            offsets: true,
            files: HashMap::new(),
            reads: HashMap::new(),
            seen: Arc::new(Seen::default()),
            range_log: Mutex::new(Vec::new()),
        }
    }

    pub(super) fn file(mut self, at: &str, bytes: &[u8]) -> Self {
        self.files.insert(at.to_owned(), bytes.to_vec());
        self
    }

    pub(super) fn read(mut self, at: &str, script: ReadScript) -> Self {
        self.reads.insert(at.to_owned(), script);
        self
    }

    /// One operation at a time, like a phone.
    pub(super) fn single_pipe(mut self, backend: BackendKind) -> Self {
        self.ops = 1;
        self.backend = backend;
        self
    }

    pub(super) fn backend(mut self, backend: BackendKind) -> Self {
        self.backend = backend;
        self
    }

    pub(super) fn without_ranges(mut self) -> Self {
        self.ranges = false;
        self
    }

    pub(super) fn without_offsets(mut self) -> Self {
        self.offsets = false;
        self
    }

    /// Counts into `seen` instead of its own: two volumes of one device.
    pub(super) fn sharing(mut self, seen: &Arc<Seen>) -> Self {
        self.seen = Arc::clone(seen);
        self
    }

    pub(super) fn shared(self) -> Arc<Self> {
        Arc::new(self)
    }

    fn bytes_of(&self, at: &AppPath) -> Result<&Vec<u8>, VolumeError> {
        self.files
            .get(at.as_str())
            .ok_or_else(|| VolumeError::NotFound(at.as_str().to_owned()))
    }

    async fn open_at(&self, at: &AppPath, offset: u64) -> Result<Box<dyn VolumeReadStream>, VolumeError> {
        let script = self.reads.get(at.as_str()).cloned().unwrap_or_default();
        if script.silent {
            std::future::pending::<()>().await;
        }
        let bytes = self.bytes_of(at)?.clone();
        self.seen.streams_opened.fetch_add(1, Ordering::SeqCst);
        self.seen.enter();
        let stream: Box<dyn VolumeReadStream> = Box::new(ScriptedStream {
            declares: script.declares.unwrap_or(StreamLength::Known(bytes.len() as u64)),
            at: usize::try_from(offset).expect("a test offset").min(bytes.len()),
            bytes,
            turn: 0,
            script,
            seen: Arc::clone(&self.seen),
            open: true,
        });
        Ok(stream)
    }
}

impl Volume for ScriptedVolume {
    fn name(&self) -> &str {
        "Scripted"
    }

    fn root(&self) -> &AppPath {
        &self.root
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn backend_kind(&self) -> BackendKind {
        self.backend
    }

    fn max_concurrent_ops(&self) -> usize {
        self.ops
    }

    fn list_directory<'a>(
        &'a self,
        _path: &'a AppPath,
        _on_progress: Option<&'a (dyn Fn(ListingProgress) + Sync)>,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<FileEntry>, VolumeError>> + Send + 'a>> {
        Box::pin(async { Err(VolumeError::NotSupported) })
    }

    fn get_metadata<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<FileEntry, VolumeError>> + Send + 'a>> {
        Box::pin(async move { Err(VolumeError::NotFound(path.as_str().to_owned())) })
    }

    fn open_read_stream<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<Box<dyn VolumeReadStream>, VolumeError>> + Send + 'a>> {
        Box::pin(self.open_at(path, 0))
    }

    fn open_read_stream_at_offset<'a>(
        &'a self,
        path: &'a AppPath,
        offset: u64,
    ) -> Pin<Box<dyn Future<Output = Result<Box<dyn VolumeReadStream>, VolumeError>> + Send + 'a>> {
        Box::pin(async move {
            if !self.offsets {
                return Err(VolumeError::NotSupported);
            }
            self.open_at(path, offset).await
        })
    }

    fn read_range<'a>(
        &'a self,
        path: &'a AppPath,
        offset: u64,
        len: usize,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<u8>, VolumeError>> + Send + 'a>> {
        Box::pin(async move {
            if !self.ranges {
                return Err(VolumeError::NotSupported);
            }
            let script = self.reads.get(path.as_str()).cloned().unwrap_or_default();
            if script.silent {
                std::future::pending::<()>().await;
            }
            self.seen.enter();
            self.seen.range_reads.fetch_add(1, Ordering::SeqCst);
            self.range_log.lock_ignore_poison().push((offset, len));
            // A breath inside the read, so another read started meanwhile would
            // overlap it and show in `most_live`.
            crate::rt::task::yield_now().await;
            let answer = self.bytes_of(path).map(|bytes| {
                let start = usize::try_from(offset).expect("a test offset").min(bytes.len());
                bytes[start..(start + len).min(bytes.len())].to_vec()
            });
            let answer = match (answer, script.fail_after) {
                (Ok(bytes), Some(after)) if offset as usize + bytes.len() > after => {
                    Err(VolumeError::DeviceDisconnected("the test drive left".into()))
                }
                (answer, _) => answer,
            };
            self.seen.leave();
            answer
        })
    }
}

struct ScriptedStream {
    bytes: Vec<u8>,
    at: usize,
    turn: usize,
    declares: StreamLength,
    script: ReadScript,
    seen: Arc<Seen>,
    open: bool,
}

impl ScriptedStream {
    fn close(&mut self) {
        if std::mem::replace(&mut self.open, false) {
            self.seen.leave();
        }
    }
}

impl Drop for ScriptedStream {
    fn drop(&mut self) {
        self.close();
    }
}

impl VolumeReadStream for ScriptedStream {
    fn next_chunk(&mut self) -> Pin<Box<dyn Future<Output = Option<Result<Vec<u8>, VolumeError>>> + Send + '_>> {
        Box::pin(async move {
            self.seen.chunks_read.fetch_add(1, Ordering::SeqCst);
            if self.script.fail_after.is_some_and(|after| self.at >= after) {
                return Some(Err(VolumeError::DeviceDisconnected("the test drive left".into())));
            }
            if self.at >= self.bytes.len() {
                return None;
            }
            let size = match self.script.chunks.as_slice() {
                [] => self.bytes.len(),
                sizes => sizes[self.turn % sizes.len()],
            };
            self.turn += 1;
            let end = (self.at + size).min(self.bytes.len());
            let chunk = self.bytes[self.at..end].to_vec();
            self.at = end;
            Some(Ok(chunk))
        })
    }

    fn total_size(&self) -> StreamLength {
        self.declares
    }

    fn bytes_read(&self) -> u64 {
        self.at as u64
    }

    fn modified_at(&self) -> Option<std::time::SystemTime> {
        None
    }

    fn cancel_and_release(&mut self) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        Box::pin(async move {
            self.seen.streams_released.fetch_add(1, Ordering::SeqCst);
            self.close();
        })
    }
}
