//! [`StatsThroughLinks`]: a server whose stat follows links.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use cmdr_fs::app_path::{AppPath, AppPathBuf, PathArithmetic};
use cmdr_fs::entry::FileEntry;
use cmdr_fs::volume::{InMemoryVolume, ListingProgress, Volume, VolumeError};

/// `inner`'s files the way SFTP, SMB, and NFS answer for them: `get_metadata` follows every
/// link on the way and the one at the path itself, while `entry_kind` and a listing report a
/// link as the link. `InMemoryVolume` never follows one, so on its own it can't stand in for
/// that.
pub(crate) struct StatsThroughLinks {
    inner: Arc<InMemoryVolume>,
    /// Takes the deletes, once the links on the way are followed.
    deletes: Arc<dyn Volume>,
}

impl StatsThroughLinks {
    pub(crate) fn over(inner: &Arc<InMemoryVolume>) -> Arc<dyn Volume> {
        Self::deleting_through(inner, Arc::clone(inner) as Arc<dyn Volume>)
    }

    /// [`Self::over`] with `deletes`, a wrapper over the same `inner`, asked to delete.
    pub(crate) fn deleting_through(inner: &Arc<InMemoryVolume>, deletes: Arc<dyn Volume>) -> Arc<dyn Volume> {
        Arc::new(Self {
            inner: Arc::clone(inner),
            deletes,
        })
    }
}

impl Volume for StatsThroughLinks {
    fn name(&self) -> &str {
        self.inner.name()
    }

    fn root(&self) -> &AppPath {
        self.inner.root()
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn backend_kind(&self) -> cmdr_fs::volume::BackendKind {
        cmdr_fs::volume::BackendKind::Sftp
    }

    fn local_path(&self) -> Option<AppPathBuf> {
        None
    }

    fn list_directory<'a>(
        &'a self,
        path: &'a AppPath,
        on_progress: Option<&'a (dyn Fn(ListingProgress) + Sync)>,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<FileEntry>, VolumeError>> + Send + 'a>> {
        self.inner.list_directory(path, on_progress)
    }

    fn get_metadata<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<FileEntry, VolumeError>> + Send + 'a>> {
        Box::pin(async move {
            let reached = self
                .inner
                .canonical_app_path(path)
                .ok_or_else(|| VolumeError::NotFound(path.as_str().to_owned()))?;
            self.inner.get_metadata(&reached).await
        })
    }

    fn entry_kind<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<cmdr_fs::volume::EntryKind, VolumeError>> + Send + 'a>> {
        self.inner.entry_kind(path)
    }

    fn delete<'a>(&'a self, path: &'a AppPath) -> Pin<Box<dyn Future<Output = Result<(), VolumeError>> + Send + 'a>> {
        // The links on the way are followed, one at the path itself is removed as the link.
        Box::pin(async move {
            let (Some(folder), Some(name)) = (path.parent(), path.file_name()) else {
                return Err(VolumeError::NotSupported);
            };
            let reached = self
                .inner
                .canonical_app_path(folder)
                .and_then(|folder| folder.join(name).ok())
                .ok_or_else(|| VolumeError::NotFound(path.as_str().to_owned()))?;
            self.deletes.delete(&reached).await
        })
    }
}
