//! [`HeldVolume`]: an in-memory volume on which something else holds a path for a while,
//! so its removal or rename is refused as in use, a set number of times or for good.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use cmdr_fs::app_path::AppPath;
use cmdr_fs::entry::FileEntry;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::metadata::MetadataAsk;
use cmdr_fs::os_error::OsErrorClass;
use cmdr_fs::volume::{InMemoryVolume, NodeIdentity, VolumeError, VolumeReadStream};
use tokio_util::sync::CancellationToken;

/// What a volume answers for a path the OS calls busy (`EBUSY`, `ERROR_BUSY`).
pub(crate) fn busy_error() -> VolumeError {
    VolumeError::IoError {
        message: "Resource busy".into(),
        raw_os_error: OsErrorClass::Busy.host_code(),
    }
}

/// Called after each refusal, with how many there were so far: where a cell saves over the
/// held file, or stops the undo.
type OnRefusal = Box<dyn Fn(&InMemoryVolume, usize) + Send + Sync>;

pub(crate) struct HeldVolume {
    inner: Arc<InMemoryVolume>,
    /// How many more tries each held path refuses, and with what.
    held: Mutex<HashMap<String, (usize, VolumeError)>>,
    /// Every try to remove or rename a path, held or not, in order.
    tries: Mutex<Vec<String>>,
    on_refusal: Option<OnRefusal>,
    /// What opening any file to read is refused with.
    unreadable: Mutex<Option<VolumeError>>,
    /// What the next question for a path's node is refused with.
    lost_look: Mutex<Option<VolumeError>>,
    /// Whether it tells no sizes.
    sizeless: AtomicBool,
    /// Called once, right after the next file was opened to read.
    once_opened: Mutex<Option<OnceOpened>>,
}

/// What a cell does behind a read that has its bytes already.
type OnceOpened = Box<dyn FnOnce() + Send>;

impl HeldVolume {
    /// Run `act` right after the next file is opened to read, whose bytes are the ones from
    /// before it.
    pub(crate) fn once_opened(&self, act: impl FnOnce() + Send + 'static) {
        *self.once_opened.lock_ignore_poison() = Some(Box::new(act));
    }

    /// Refuse every read with `error` from now on, or none.
    pub(crate) fn refuse_reads(&self, error: Option<VolumeError>) {
        *self.unreadable.lock_ignore_poison() = error;
    }

    /// Refuse the next question for a path's node with `error`.
    pub(crate) fn lose_the_next_look(&self, error: VolumeError) {
        *self.lost_look.lock_ignore_poison() = Some(error);
    }

    /// Whether a lost look is still ahead.
    pub(crate) fn has_a_look_to_lose(&self) -> bool {
        self.lost_look.lock_ignore_poison().is_some()
    }

    /// Tell no sizes from now on.
    pub(crate) fn tell_no_sizes(&self) {
        self.sizeless.store(true, Ordering::Relaxed);
    }

    pub(crate) fn over(inner: &Arc<InMemoryVolume>) -> Self {
        Self {
            inner: Arc::clone(inner),
            held: Mutex::new(HashMap::new()),
            tries: Mutex::new(Vec::new()),
            on_refusal: None,
            unreadable: Mutex::new(None),
            lost_look: Mutex::new(None),
            sizeless: AtomicBool::new(false),
            once_opened: Mutex::new(None),
        }
    }

    /// Refuse the next `tries` tries on `path` with `error`.
    pub(crate) fn holding(self, path: &str, tries: usize, error: VolumeError) -> Self {
        self.held.lock_ignore_poison().insert(path.to_string(), (tries, error));
        self
    }

    /// Refuse every try on `path`.
    pub(crate) fn holding_for_good(self, path: &str) -> Self {
        self.holding(path, usize::MAX, busy_error())
    }

    /// [`Self::holding_for_good`] from now on, for a path the cell used before.
    pub(crate) fn hold_for_good(&self, path: &str) {
        self.held
            .lock_ignore_poison()
            .insert(path.to_string(), (usize::MAX, busy_error()));
    }

    /// Refuse the next `tries` tries on `path` as in use, from now on.
    pub(crate) fn hold_times(&self, path: &str, tries: usize) {
        self.held
            .lock_ignore_poison()
            .insert(path.to_string(), (tries, busy_error()));
    }

    /// Whatever held `path` lets it go.
    pub(crate) fn let_go(&self, path: &str) {
        self.held.lock_ignore_poison().remove(path);
    }

    pub(crate) fn on_refusal(mut self, act: impl Fn(&InMemoryVolume, usize) + Send + Sync + 'static) -> Self {
        self.on_refusal = Some(Box::new(act));
        self
    }

    /// [`Self::holding`], for a path a cell learns only while it runs.
    pub(crate) fn hold(&self, path: &AppPath, tries: usize, error: VolumeError) {
        self.held
            .lock_ignore_poison()
            .insert(path.wire().to_string(), (tries, error));
    }

    /// How often `path` was tried.
    pub(crate) fn tries_at(&self, path: &str) -> usize {
        self.tries
            .lock_ignore_poison()
            .iter()
            .filter(|tried| *tried == path)
            .count()
    }

    /// Every try, in order.
    pub(crate) fn tried(&self) -> Vec<String> {
        self.tries.lock_ignore_poison().clone()
    }

    fn refusal(&self, path: &AppPath) -> Option<VolumeError> {
        let key = path.wire().to_string();
        self.tries.lock_ignore_poison().push(key.clone());
        let error = {
            let mut held = self.held.lock_ignore_poison();
            let (left, error) = held.get_mut(&key)?;
            *left = left.checked_sub(1)?;
            error.clone()
        };
        if let Some(act) = &self.on_refusal {
            act(&self.inner, self.tries_at(&key));
        }
        Some(error)
    }
}

type Opened<'a> = Pin<Box<dyn Future<Output = Result<Box<dyn VolumeReadStream>, VolumeError>> + Send + 'a>>;
type Answer<'a> = Pin<Box<dyn Future<Output = Result<(), VolumeError>> + Send + 'a>>;

crate::forward_volume_methods!(impl Volume for HeldVolume, inner => every_other_method {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn get_metadata<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<FileEntry, VolumeError>> + Send + 'a>> {
        Box::pin(async move {
            let entry = self.inner.get_metadata(path).await?;
            let size = entry.size.filter(|_| !self.sizeless.load(Ordering::Relaxed));
            Ok(FileEntry { size, ..entry })
        })
    }

    fn node_identity<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<Option<NodeIdentity>, VolumeError>> + Send + 'a>> {
        match self.lost_look.lock_ignore_poison().take() {
            Some(e) => Box::pin(async move { Err(e) }),
            None => self.inner.node_identity(path),
        }
    }

    fn delete<'a>(&'a self, path: &'a AppPath) -> Answer<'a> {
        match self.refusal(path) {
            Some(e) => Box::pin(async move { Err(e) }),
            None => self.inner.delete(path),
        }
    }

    fn delete_directory<'a>(&'a self, path: &'a AppPath, cancel: Option<&'a CancellationToken>) -> Answer<'a> {
        match self.refusal(path) {
            Some(e) => Box::pin(async move { Err(e) }),
            None => self.inner.delete_directory(path, cancel),
        }
    }

    fn open_read_stream<'a>(&'a self, path: &'a AppPath) -> Opened<'a> {
        Box::pin(async move {
            if let Some(refused) = self.unreadable.lock_ignore_poison().clone() {
                return Err(refused);
            }
            let stream = self.inner.open_read_stream(path).await;
            if let Some(act) = self.once_opened.lock_ignore_poison().take() {
                act();
            }
            stream
        })
    }

    fn open_read_stream_with_hint<'a>(&'a self, path: &'a AppPath, _size_hint: Option<u64>) -> Opened<'a> {
        self.open_read_stream(path)
    }

    fn open_read_stream_for_copy<'a>(
        &'a self,
        path: &'a AppPath,
        _size_hint: Option<u64>,
        _ask: MetadataAsk,
    ) -> Opened<'a> {
        self.open_read_stream(path)
    }

    fn rename<'a>(&'a self, from: &'a AppPath, to: &'a AppPath, force: bool) -> Answer<'a> {
        match self.refusal(from) {
            Some(e) => Box::pin(async move { Err(e) }),
            None => self.inner.rename(from, to, force),
        }
    }
});
