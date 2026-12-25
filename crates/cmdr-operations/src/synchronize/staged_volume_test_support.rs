//! [`StagedVolume`]: a volume a cell can hold at one moment of a run (an open waits until the
//! cell lets it go), or that turns one open or one write down. For the endings of a type
//! replacement: the cell cancels, quits, or changes something while the run stands still, so
//! no cell measures time.

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use cmdr_fs::app_path::{AppPath, AppPathBuf, PathArithmetic};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::staging::STAGING_TEMP_MARKER;
use cmdr_fs::volume::{
    SpaceInfo, StreamLength, StreamWriteProgress, StreamWritten, Volume, VolumeError, VolumeReadStream, WriteMode,
};
use tokio::sync::Semaphore;

/// What an armed open or delete does.
enum Meets {
    /// Waits until [`StagedVolume::release`].
    Hold,
    /// Answers this.
    Fail(VolumeError),
}

pub(super) struct StagedVolume {
    inner: Arc<dyn Volume>,
    /// The Nth open (1-based) of this path, and what it does.
    open: Option<(AppPathBuf, usize, Meets)>,
    opens: AtomicUsize,
    /// The Nth write (1-based), and its answer.
    write: Option<(usize, VolumeError)>,
    writes: AtomicUsize,
    /// The first delete of an item of this name, and what it does.
    delete: Mutex<Option<(String, Meets)>>,
    /// The Nth delete (1-based) of an item under a scratch name, and what it does.
    scratch: Option<(usize, Meets)>,
    scratches: AtomicUsize,
    /// The first rename of an item of this name, and what it does.
    rename: Mutex<Option<(String, Meets)>>,
    /// What the first question about its room answers.
    space: Mutex<Option<VolumeError>>,
    reached: Semaphore,
    released: Semaphore,
}

impl StagedVolume {
    pub(super) fn over(inner: Arc<dyn Volume>) -> Self {
        Self {
            inner,
            open: None,
            opens: AtomicUsize::new(0),
            write: None,
            writes: AtomicUsize::new(0),
            delete: Mutex::new(None),
            scratch: None,
            scratches: AtomicUsize::new(0),
            rename: Mutex::new(None),
            space: Mutex::new(None),
            reached: Semaphore::new(0),
            released: Semaphore::new(0),
        }
    }

    /// The `nth` open of `path` waits until [`Self::release`].
    pub(super) fn holding_open(mut self, path: AppPathBuf, nth: usize) -> Self {
        self.open = Some((path, nth, Meets::Hold));
        self
    }

    /// The `nth` open of `path` answers `error`.
    pub(super) fn failing_open(mut self, path: AppPathBuf, nth: usize, error: VolumeError) -> Self {
        self.open = Some((path, nth, Meets::Fail(error)));
        self
    }

    /// The `nth` write answers `error`, whatever it writes.
    pub(super) fn failing_write(mut self, nth: usize, error: VolumeError) -> Self {
        self.write = Some((nth, error));
        self
    }

    /// The first delete of an item named `name` answers `error`.
    pub(super) fn failing_delete_of(self, name: &str, error: VolumeError) -> Self {
        *self.delete.lock_ignore_poison() = Some((name.to_string(), Meets::Fail(error)));
        self
    }

    /// The first delete of an item named `name` waits until [`Self::release`].
    pub(super) fn holding_delete_of(self, name: &str) -> Self {
        *self.delete.lock_ignore_poison() = Some((name.to_string(), Meets::Hold));
        self
    }

    /// The `nth` delete of an item under a scratch name answers `error`.
    pub(super) fn failing_scratch_delete(mut self, nth: usize, error: VolumeError) -> Self {
        self.scratch = Some((nth, Meets::Fail(error)));
        self
    }

    /// The `nth` delete of an item under a scratch name waits until [`Self::release`].
    pub(super) fn holding_scratch_delete(mut self, nth: usize) -> Self {
        self.scratch = Some((nth, Meets::Hold));
        self
    }

    /// The first rename of an item named `name` answers `error`.
    pub(super) fn failing_rename_of(self, name: &str, error: VolumeError) -> Self {
        *self.rename.lock_ignore_poison() = Some((name.to_string(), Meets::Fail(error)));
        self
    }

    /// The first rename of an item named `name` waits until [`Self::release`].
    pub(super) fn holding_rename_of(self, name: &str) -> Self {
        *self.rename.lock_ignore_poison() = Some((name.to_string(), Meets::Hold));
        self
    }

    /// The first question about its room answers `error`.
    pub(super) fn failing_space(self, error: VolumeError) -> Self {
        *self.space.lock_ignore_poison() = Some(error);
        self
    }

    /// Waits until the armed moment came.
    pub(super) async fn reached(&self) {
        let waited = tokio::time::timeout(super::test_support::WAIT, self.reached.acquire()).await;
        waited
            .expect("the run got to the armed moment")
            .expect("never closed")
            .forget();
    }

    /// Lets a held open go.
    pub(super) fn release(&self) {
        self.released.add_permits(1);
    }

    async fn meet_open(&self, path: &AppPath) -> Result<(), VolumeError> {
        let Some((at, nth, act)) = &self.open else {
            return Ok(());
        };
        if **at != *path || self.opens.fetch_add(1, Ordering::SeqCst) + 1 != *nth {
            return Ok(());
        }
        self.meet(act).await
    }

    async fn meet_delete(&self, path: &AppPath) -> Result<(), VolumeError> {
        if let Some((nth, act)) = &self.scratch
            && path
                .file_name()
                .is_some_and(|name| name.wire().contains(STAGING_TEMP_MARKER))
            && self.scratches.fetch_add(1, Ordering::SeqCst) + 1 == *nth
        {
            return self.meet(act).await;
        }
        self.meet_named(&self.delete, path).await
    }

    async fn meet_named(&self, armed: &Mutex<Option<(String, Meets)>>, path: &AppPath) -> Result<(), VolumeError> {
        let name = path.file_name().map(|name| name.wire().into_owned());
        let armed = {
            let mut armed = armed.lock_ignore_poison();
            armed.take_if(|(wanted, _)| Some(&*wanted) == name.as_ref())
        };
        match armed {
            Some((_, act)) => self.meet(&act).await,
            None => Ok(()),
        }
    }

    async fn meet(&self, act: &Meets) -> Result<(), VolumeError> {
        self.reached.add_permits(1);
        match act {
            Meets::Hold => {
                self.released.acquire().await.expect("never closed").forget();
                Ok(())
            }
            Meets::Fail(error) => Err(error.clone()),
        }
    }
}

type Opening<'a> = Pin<Box<dyn Future<Output = Result<Box<dyn VolumeReadStream>, VolumeError>> + Send + 'a>>;
type Answer<'a> = Pin<Box<dyn Future<Output = Result<(), VolumeError>> + Send + 'a>>;

crate::forward_volume_methods!(impl Volume for StagedVolume, inner => every_other_method {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn open_read_stream<'a>(&'a self, path: &'a AppPath) -> Opening<'a> {
        Box::pin(async move {
            self.meet_open(path).await?;
            self.inner.open_read_stream(path).await
        })
    }

    fn open_read_stream_for_copy<'a>(
        &'a self,
        path: &'a AppPath,
        size_hint: Option<u64>,
        ask: cmdr_fs::metadata::MetadataAsk,
    ) -> Opening<'a> {
        Box::pin(async move {
            self.meet_open(path).await?;
            self.inner.open_read_stream_for_copy(path, size_hint, ask).await
        })
    }

    fn write_from_stream<'a>(
        &'a self,
        dest: &'a AppPath,
        mode: WriteMode,
        length: StreamLength,
        stream: Box<dyn VolumeReadStream>,
        on_progress: &'a (dyn Fn(StreamWriteProgress) -> std::ops::ControlFlow<()> + Sync),
    ) -> Pin<Box<dyn Future<Output = Result<StreamWritten, VolumeError>> + Send + 'a>> {
        let nth = self.writes.fetch_add(1, Ordering::SeqCst) + 1;
        match &self.write {
            Some((armed, error)) if *armed == nth => {
                self.reached.add_permits(1);
                Box::pin(async move { Err(error.clone()) })
            }
            _ => self.inner.write_from_stream(dest, mode, length, stream, on_progress),
        }
    }

    fn rename<'a>(&'a self, from: &'a AppPath, to: &'a AppPath, force: bool) -> Answer<'a> {
        Box::pin(async move {
            self.meet_named(&self.rename, from).await?;
            self.inner.rename(from, to, force).await
        })
    }

    fn get_space_info_at<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<SpaceInfo, VolumeError>> + Send + 'a>> {
        match self.space.lock_ignore_poison().take() {
            Some(error) => Box::pin(async move { Err(error) }),
            None => self.inner.get_space_info_at(path),
        }
    }

    fn delete<'a>(&'a self, path: &'a AppPath) -> Answer<'a> {
        Box::pin(async move {
            self.meet_delete(path).await?;
            self.inner.delete(path).await
        })
    }

    fn delete_with_cancel<'a>(
        &'a self,
        path: &'a AppPath,
        cancel: Option<&'a tokio_util::sync::CancellationToken>,
    ) -> Answer<'a> {
        Box::pin(async move {
            self.meet_delete(path).await?;
            self.inner.delete_with_cancel(path, cancel).await
        })
    }
});
