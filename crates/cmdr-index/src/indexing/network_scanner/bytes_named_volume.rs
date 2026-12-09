//! A test backend whose server names things in raw bytes, spelled the way every remote and
//! device backend is (#1310): its rows carry the server's names through its own alphabet
//! ([`spelled`]: `AppNameBuf::from_native_text` with `Namer::Bytes`), and every app path it's
//! asked about crosses back through that alphabet (`native_text_in`), so a path whose server
//! name isn't text in it (a byte escape naming no UTF-8 name, a unit escape) answers
//! `NotFound`, as SFTP, ADB, and the rest do.
//!
//! The inner [`InMemoryVolume`] keys each row by its app spelling, so a path that came through
//! the backend's door finds its entry, and the gate here refuses the one that didn't before the
//! inner tree is asked.

use std::future::Future;
use std::pin::Pin;

use cmdr_fs::app_path::{AppNameBuf, AppPath, Namer};
use cmdr_fs::entry::FileEntry;
use cmdr_fs::volume::{InMemoryVolume, ListingProgress, Volume, VolumeError};

type Fut<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// [`InMemoryVolume`] behind a bytes-named server's door (module docs).
pub(crate) struct BytesNamedVolume {
    inner: InMemoryVolume,
}

impl BytesNamedVolume {
    /// `inner`'s tree, its entries spelled through the server's alphabet ([`spelled`]).
    pub(crate) fn new(inner: InMemoryVolume) -> Self {
        Self { inner }
    }

    /// `path`, or `NotFound` for a path whose server name isn't text in the bytes alphabet, as
    /// a backend's `RemoteRoot::to_remote` crossing answers.
    fn listed(path: &AppPath) -> Result<&AppPath, VolumeError> {
        match path.native_text_in(Namer::Bytes) {
            Some(_) => Ok(path),
            None => Err(VolumeError::NotFound(path.wire().into_owned())),
        }
    }
}

/// `listed`, a name as the server lists it, in the app spelling its row carries: the server's
/// own alphabet (bytes), so a literal escape-range code point is escaped as literal.
pub(crate) fn spelled(listed: &str) -> String {
    AppNameBuf::from_native_text(listed, Namer::Bytes)
        .expect("a plain name")
        .wire()
        .into_owned()
}

impl Volume for BytesNamedVolume {
    fn name(&self) -> &str {
        self.inner.name()
    }
    fn root(&self) -> &AppPath {
        self.inner.root()
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn list_directory<'a>(
        &'a self,
        path: &'a AppPath,
        on_progress: Option<&'a (dyn Fn(ListingProgress) + Sync)>,
    ) -> Fut<'a, Result<Vec<FileEntry>, VolumeError>> {
        Box::pin(async move { self.inner.list_directory(Self::listed(path)?, on_progress).await })
    }
    fn get_metadata<'a>(&'a self, path: &'a AppPath) -> Fut<'a, Result<FileEntry, VolumeError>> {
        Box::pin(async move { self.inner.get_metadata(Self::listed(path)?).await })
    }
    fn exists<'a>(&'a self, path: &'a AppPath) -> Fut<'a, bool> {
        Box::pin(async move {
            match Self::listed(path) {
                Ok(listed) => self.inner.exists(listed).await,
                Err(_) => false,
            }
        })
    }
    fn is_directory<'a>(&'a self, path: &'a AppPath) -> Fut<'a, Result<bool, VolumeError>> {
        Box::pin(async move { self.inner.is_directory(Self::listed(path)?).await })
    }
}
