//! [`FatOnLinux`]: a volume that treats names as Linux's vfat and exfat drivers do, over an
//! in-memory one. Both drop every trailing period of a name with no error, on a lookup and on a
//! create, so `dir.` is `dir` and `mkdir dir.` beside `dir` answers "already there" (measured on
//! real images: `docs/notes/fat-folder-names-on-linux-2026-12-23.md`).
//!
//! `name_rules::name_rules_on` answers [`FatOnLinux::rules_at`] for it, as a probe of a mounted
//! stick does, so a cell runs the engine's own path from the probe on.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use cmdr_fs::app_path::{AppPath, AppPathBuf, PathArithmetic};
use cmdr_fs::entry::FileEntry;
use cmdr_fs::validation::{NameRules, NameTier};
use cmdr_fs::volume::{
    DirectoryCreation, InMemoryVolume, ListingProgress, StreamLength, StreamWriteProgress, StreamWritten, Volume,
    VolumeError, VolumeReadStream, WriteMode,
};

use crate::forward_volume_methods;

type Answer<'a, T> = Pin<Box<dyn Future<Output = Result<T, VolumeError>> + Send + 'a>>;

/// A Linux host's vfat stick: the characters and a trailing period refused.
pub(crate) fn fat_on_linux() -> NameRules {
    NameRules {
        windows_characters: NameTier::Refuse,
        reserved_names: NameTier::Warn,
        ..NameRules::windows_format()
    }
}

/// See the module docs.
pub(crate) struct FatOnLinux {
    inner: Arc<InMemoryVolume>,
    /// Where the stick is mounted, on a disk that keeps every name around it. `None`: the whole
    /// volume is the stick.
    mounted_at: Option<AppPathBuf>,
}

impl FatOnLinux {
    pub(crate) fn over(inner: InMemoryVolume) -> Self {
        Self {
            inner: Arc::new(inner),
            mounted_at: None,
        }
    }

    /// A disk that keeps every name, with a stick mounted at `mounted_at` in it.
    pub(crate) fn mounted_at(inner: InMemoryVolume, mounted_at: AppPathBuf) -> Self {
        Self {
            inner: Arc::new(inner),
            mounted_at: Some(mounted_at),
        }
    }

    /// The rules a probe of `dir` finds.
    pub(crate) fn rules_at(&self, dir: &AppPath) -> NameRules {
        match &self.mounted_at {
            Some(mount) if !dir.starts_with(mount) => NameRules::POSIX,
            _ => fat_on_linux(),
        }
    }

    /// `path` as the driver holding it reads it: each name on the stick without its trailing
    /// periods.
    fn as_the_driver_reads(&self, path: &AppPath) -> AppPathBuf {
        if self.rules_at(path) == NameRules::POSIX {
            return path.to_owned();
        }
        let names: Vec<&str> = path
            .as_str()
            .split('/')
            .map(|name| name.trim_end_matches('.'))
            .collect();
        AppPath::from_normalized(&names.join("/"))
            .expect("a canonical path without its periods")
            .to_owned()
    }
}

impl Volume for FatOnLinux {
    forward_volume_methods!(
        inner => name, root, is_writable, lane_key, get_space_info, supports_streaming, supports_export,
        operations_are_local, create_directory_errors_on_existing_dir, metadata_caps, max_concurrent_ops,
        supports_unknown_length_writes, supports_atomic_replace_rename, flush_writes,
    );

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn list_directory<'a>(
        &'a self,
        path: &'a AppPath,
        on_progress: Option<&'a (dyn Fn(ListingProgress) + Sync)>,
    ) -> Answer<'a, Vec<FileEntry>> {
        Box::pin(async move {
            self.inner
                .list_directory(&self.as_the_driver_reads(path), on_progress)
                .await
        })
    }

    fn get_metadata<'a>(&'a self, path: &'a AppPath) -> Answer<'a, FileEntry> {
        Box::pin(async move { self.inner.get_metadata(&self.as_the_driver_reads(path)).await })
    }

    fn exists<'a>(&'a self, path: &'a AppPath) -> Pin<Box<dyn Future<Output = bool> + Send + 'a>> {
        Box::pin(async move { self.inner.exists(&self.as_the_driver_reads(path)).await })
    }

    fn is_directory<'a>(&'a self, path: &'a AppPath) -> Answer<'a, bool> {
        Box::pin(async move { self.inner.is_directory(&self.as_the_driver_reads(path)).await })
    }

    fn create_directory<'a>(&'a self, path: &'a AppPath) -> Answer<'a, ()> {
        Box::pin(async move { self.inner.create_directory(&self.as_the_driver_reads(path)).await })
    }

    fn create_directory_all<'a>(&'a self, path: &'a AppPath) -> Answer<'a, DirectoryCreation> {
        Box::pin(async move { self.inner.create_directory_all(&self.as_the_driver_reads(path)).await })
    }

    fn create_file<'a>(&'a self, path: &'a AppPath, content: &'a [u8]) -> Answer<'a, ()> {
        Box::pin(async move { self.inner.create_file(&self.as_the_driver_reads(path), content).await })
    }

    fn delete<'a>(&'a self, path: &'a AppPath) -> Answer<'a, ()> {
        Box::pin(async move { self.inner.delete(&self.as_the_driver_reads(path)).await })
    }

    fn rename<'a>(&'a self, from: &'a AppPath, to: &'a AppPath, force: bool) -> Answer<'a, ()> {
        Box::pin(async move {
            let (from, to) = (self.as_the_driver_reads(from), self.as_the_driver_reads(to));
            self.inner.rename(&from, &to, force).await
        })
    }

    fn open_read_stream<'a>(&'a self, path: &'a AppPath) -> Answer<'a, Box<dyn VolumeReadStream>> {
        Box::pin(async move { self.inner.open_read_stream(&self.as_the_driver_reads(path)).await })
    }

    fn write_from_stream<'a>(
        &'a self,
        dest: &'a AppPath,
        mode: WriteMode,
        length: StreamLength,
        stream: Box<dyn VolumeReadStream>,
        on_progress: &'a (dyn Fn(StreamWriteProgress) -> std::ops::ControlFlow<()> + Sync),
    ) -> Answer<'a, StreamWritten> {
        Box::pin(async move {
            let dest = self.as_the_driver_reads(dest);
            self.inner
                .write_from_stream(&dest, mode, length, stream, on_progress)
                .await
        })
    }
}
