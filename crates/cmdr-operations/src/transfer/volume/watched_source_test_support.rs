//! [`WatchedSource`]: a source volume that tells a test each time a move's sweep looks at an
//! original or removes one, so a Cancel or a Pause lands at an exact place: before the first
//! original goes, between two, or deep inside a folder. ❌ Never by the clock.

use std::future::Future;
use std::num::NonZeroUsize;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use cmdr_fs::app_path::{AppPath, AppPathBuf, PathArithmetic};
use cmdr_fs::entry::FileEntry;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::volume::{EntryKind, Volume, VolumeError, XattrNames};
use tokio_util::sync::CancellationToken;

type Answer<'a, T> = Pin<Box<dyn Future<Output = Result<T, VolumeError>> + Send + 'a>>;

/// What the volume was just asked, as the watcher hears it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Moment {
    /// About to answer a stat or a listing.
    Looks,
    /// About to say which attributes some items wear.
    AsksAttributes,
    /// Done with a request that removed something, the `nth` one so far.
    Removed {
        /// One for the first removal.
        nth: usize,
    },
}

/// One request that removed something.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Removal {
    paths: Vec<String>,
    /// It removed an emptied folder, so nobody's data.
    folder: bool,
}

type Watcher = Box<dyn Fn(Moment) + Send + Sync>;

/// A volume whose removals and reads a test watches (module doc).
pub(crate) struct WatchedSource {
    inner: Arc<dyn Volume>,
    batch: Option<NonZeroUsize>,
    /// What each removal took, in order: one entry per request.
    removals: Mutex<Vec<Removal>>,
    watcher: Mutex<Option<Watcher>>,
}

impl WatchedSource {
    /// Watches `inner`, removing up to `batch` files in one request, or one at a time with none.
    /// With a batch it's an object store all the way: a folder there is only its objects, so it's
    /// gone with the last of them.
    pub(crate) fn batching(inner: Arc<dyn Volume>, batch: Option<usize>) -> Arc<Self> {
        Arc::new(Self {
            inner,
            batch: batch.and_then(NonZeroUsize::new),
            removals: Mutex::default(),
            watcher: Mutex::default(),
        })
    }

    /// Hears every [`Moment`] from now on. Set after the operation exists, which it stops.
    pub(crate) fn watch(&self, watcher: impl Fn(Moment) + Send + Sync + 'static) {
        *self.watcher.lock_ignore_poison() = Some(Box::new(watcher));
    }

    /// The volume underneath, for an edit the watcher shouldn't hear.
    pub(crate) fn unwatched<V: 'static>(&self) -> &V {
        self.inner.as_any().downcast_ref().expect("the volume the test wrapped")
    }

    /// Everything removed so far, in order.
    pub(crate) fn removed(&self) -> Vec<String> {
        let removals = self.removals.lock_ignore_poison();
        removals.iter().flat_map(|removal| removal.paths.clone()).collect()
    }

    /// The files that went after the `nth` request that removed something: none, once a Cancel
    /// came with it. Emptied folders still go, which no list of files names.
    pub(crate) fn files_removed_after(&self, nth: usize) -> Vec<String> {
        let removals = self.removals.lock_ignore_poison();
        let late = removals.iter().skip(nth).filter(|removal| !removal.folder);
        late.flat_map(|removal| removal.paths.clone()).collect()
    }

    /// How many requests removed something.
    pub(crate) fn requests(&self) -> usize {
        self.removals.lock_ignore_poison().len()
    }

    fn tell(&self, moment: Moment) {
        if let Some(watcher) = &*self.watcher.lock_ignore_poison() {
            watcher(moment);
        }
    }

    fn note_removed(&self, paths: Vec<String>, folder: bool) {
        let nth = {
            let mut removals = self.removals.lock_ignore_poison();
            removals.push(Removal { paths, folder });
            removals.len()
        };
        self.tell(Moment::Removed { nth });
    }
}

super::forward_volume_methods!(impl Volume for WatchedSource, inner => every_other_method {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn delete_batch_size(&self) -> Option<NonZeroUsize> {
        self.batch
    }

    fn entry_kind<'a>(&'a self, path: &'a AppPath) -> Answer<'a, EntryKind> {
        self.tell(Moment::Looks);
        self.inner.entry_kind(path)
    }

    fn get_metadata<'a>(&'a self, path: &'a AppPath) -> Answer<'a, FileEntry> {
        self.tell(Moment::Looks);
        self.inner.get_metadata(path)
    }

    fn list_directory_as_source<'a>(&'a self, path: &'a AppPath) -> Answer<'a, Vec<FileEntry>> {
        self.tell(Moment::Looks);
        self.inner.list_directory_as_source(path)
    }

    fn list_xattrs_many<'a>(
        &'a self,
        paths: &'a [AppPathBuf],
    ) -> Pin<Box<dyn Future<Output = Vec<XattrNames>> + Send + 'a>> {
        self.tell(Moment::AsksAttributes);
        self.inner.list_xattrs_many(paths)
    }

    fn delete<'a>(&'a self, path: &'a AppPath) -> Answer<'a, ()> {
        Box::pin(async move {
            self.inner.delete(path).await?;
            self.note_removed(vec![path.wire().into_owned()], false);
            Ok(())
        })
    }

    fn delete_directory<'a>(
        &'a self,
        path: &'a AppPath,
        cancel: Option<&'a CancellationToken>,
    ) -> Answer<'a, ()> {
        Box::pin(async move {
            self.inner.delete_directory(path, cancel).await?;
            self.note_removed(vec![path.wire().into_owned()], true);
            Ok(())
        })
    }

    fn delete_files<'a>(
        &'a self,
        paths: &'a [AppPathBuf],
    ) -> Pin<Box<dyn Future<Output = Vec<Result<(), VolumeError>>> + Send + 'a>> {
        Box::pin(async move {
            let Some(batch) = self.batch else {
                // The trait's own default: one `delete` at a time, a missing file deleted.
                let mut answers = Vec::new();
                for path in paths {
                    answers.push(match self.delete(path).await {
                        Err(VolumeError::NotFound(_)) => Ok(()),
                        answer => answer,
                    });
                }
                return answers;
            };
            assert!(paths.len() <= batch.get(), "a request never holds more than a batch");
            let answers = self.inner.delete_files(paths).await;
            for path in paths {
                // Empty-only, so the first folder still holding something ends it.
                let mut folder = path.parent().filter(|folder| folder.parent().is_some());
                while let Some(emptied) = folder
                    && self.inner.delete_directory(emptied, None).await.is_ok()
                {
                    folder = emptied.parent().filter(|folder| folder.parent().is_some());
                }
            }
            self.note_removed(paths.iter().map(|path| path.wire().into_owned()).collect(), false);
            answers
        })
    }
});
