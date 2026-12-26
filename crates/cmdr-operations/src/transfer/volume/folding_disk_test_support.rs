//! A disk that takes `X` and `x` for one name, as a Mac's does, on any system the suites
//! run on: it folds the names itself, over a real folder.

use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use cmdr_fs::app_path::{AppName, AppPath, AppPathBuf, PathArithmetic};
use cmdr_fs::entry::FileEntry;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::metadata::{CarriedMetadata, MetadataReport};
use cmdr_fs::volume::{
    DirectoryCreation, EntryKind, ListingProgress, StreamLength, StreamWriteProgress, StreamWritten, Volume,
    VolumeError, VolumeReadStream, WriteMode,
};
use cmdr_local::LocalVolume;
use unicode_normalization::UnicodeNormalization;

/// A real disk behind the names of a Mac's: `X` and `x`, and the two spellings of `é`, are
/// one entry, reached under any of them and stored as it was first written. It also notes
/// each change it's asked for, in order.
pub(crate) struct FoldingDisk {
    inner: Arc<LocalVolume>,
    pub(crate) changes: Mutex<Vec<Change>>,
}

/// A change a copy asked its destination for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Change {
    Folder(String),
    File(String),
    Link(String),
    Date(String),
}

impl FoldingDisk {
    pub(crate) fn new(inner: Arc<LocalVolume>) -> Self {
        Self {
            inner,
            changes: Mutex::default(),
        }
    }

    fn note(&self, change: impl Fn(String) -> Change, path: &AppPath) {
        self.changes.lock_ignore_poison().push(change(path.wire().into_owned()));
    }

    /// `path` as the disk has it: each name replaced by the stored one it means.
    fn stored<'a>(&'a self, path: &'a AppPath) -> Pin<Box<dyn Future<Output = AppPathBuf> + Send + 'a>> {
        let key = |name: &str| -> String { name.nfc().flat_map(char::to_lowercase).collect() };
        Box::pin(async move {
            let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
                return path.to_owned();
            };
            let parent = self.stored(parent).await;
            let wanted = key(&name.wire());
            let listed = self.inner.list_directory(&parent, None).await.unwrap_or_default();
            let hit = listed.iter().find(|entry| key(&entry.name.wire()) == wanted);
            let name: &AppName = hit.map_or(name, |entry| entry.name.as_app_name());
            parent.join(name).expect("a listed name joins")
        })
    }
}

type Answer<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

crate::forward_volume_methods!(impl Volume for FoldingDisk, inner => every_other_method {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    // No path the engine could hand to the OS past this double.
    fn local_path(&self) -> Option<AppPathBuf> {
        None
    }
    fn supports_local_fs_access(&self) -> bool {
        false
    }
    fn list_directory<'a>(
        &'a self,
        path: &'a AppPath,
        on_progress: Option<&'a (dyn Fn(ListingProgress) + Sync)>,
    ) -> Answer<'a, Result<Vec<FileEntry>, VolumeError>> {
        Box::pin(async move { self.inner.list_directory(&self.stored(path).await, on_progress).await })
    }
    fn get_metadata<'a>(&'a self, path: &'a AppPath) -> Answer<'a, Result<FileEntry, VolumeError>> {
        Box::pin(async move { self.inner.get_metadata(&self.stored(path).await).await })
    }
    fn exists<'a>(&'a self, path: &'a AppPath) -> Answer<'a, bool> {
        Box::pin(async move { self.inner.exists(&self.stored(path).await).await })
    }
    fn is_directory<'a>(&'a self, path: &'a AppPath) -> Answer<'a, Result<bool, VolumeError>> {
        Box::pin(async move { self.inner.is_directory(&self.stored(path).await).await })
    }
    fn entry_kind<'a>(&'a self, path: &'a AppPath) -> Answer<'a, Result<EntryKind, VolumeError>> {
        Box::pin(async move { self.inner.entry_kind(&self.stored(path).await).await })
    }
    fn read_link_target<'a>(&'a self, path: &'a AppPath) -> Answer<'a, Result<Option<PathBuf>, VolumeError>> {
        Box::pin(async move { self.inner.read_link_target(&self.stored(path).await).await })
    }
    fn create_symlink<'a>(&'a self, path: &'a AppPath, target: &'a Path) -> Answer<'a, Result<(), VolumeError>> {
        Box::pin(async move {
            self.note(Change::Link, path);
            self.inner.create_symlink(&self.stored(path).await, target).await
        })
    }
    fn create_directory<'a>(&'a self, path: &'a AppPath) -> Answer<'a, Result<(), VolumeError>> {
        Box::pin(async move {
            self.note(Change::Folder, path);
            self.inner.create_directory(&self.stored(path).await).await
        })
    }
    fn create_directory_all<'a>(&'a self, path: &'a AppPath) -> Answer<'a, Result<DirectoryCreation, VolumeError>> {
        Box::pin(async move { self.inner.create_directory_all(&self.stored(path).await).await })
    }
    fn apply_metadata<'a>(
        &'a self,
        path: &'a AppPath,
        carried: &'a CarriedMetadata,
        modified: Option<std::time::SystemTime>,
    ) -> Answer<'a, MetadataReport> {
        Box::pin(async move {
            self.note(Change::Date, path);
            self.inner.apply_metadata(&self.stored(path).await, carried, modified).await
        })
    }
    fn delete<'a>(&'a self, path: &'a AppPath) -> Answer<'a, Result<(), VolumeError>> {
        Box::pin(async move { self.inner.delete(&self.stored(path).await).await })
    }
    fn rename<'a>(
        &'a self,
        from: &'a AppPath,
        to: &'a AppPath,
        force: bool,
    ) -> Answer<'a, Result<(), VolumeError>> {
        Box::pin(async move {
            self.inner.rename(&self.stored(from).await, &self.stored(to).await, force).await
        })
    }
    fn open_read_stream<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Answer<'a, Result<Box<dyn VolumeReadStream>, VolumeError>> {
        Box::pin(async move { self.inner.open_read_stream(&self.stored(path).await).await })
    }
    fn write_from_stream<'a>(
        &'a self,
        dest: &'a AppPath,
        mode: WriteMode,
        length: StreamLength,
        stream: Box<dyn VolumeReadStream>,
        on_progress: &'a (dyn Fn(StreamWriteProgress) -> std::ops::ControlFlow<()> + Sync),
    ) -> Answer<'a, Result<StreamWritten, VolumeError>> {
        Box::pin(async move {
            self.note(Change::File, dest);
            self.inner
                .write_from_stream(&self.stored(dest).await, mode, length, stream, on_progress)
                .await
        })
    }
});
