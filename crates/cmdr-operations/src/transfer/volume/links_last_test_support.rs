//! What the suites of an archive's links share: an archive in any format beside a folder
//! it must never reach, a copy out of it onto a real disk (or one that takes `X` and `x`
//! for one name), and what everything around the destination looked like before and after.

use std::future::Future;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use cmdr_archive::test_fixtures::{LinkItem, LinksFormat, links_archive};
use cmdr_archive::{ArchiveVolume, format_for_name};
use cmdr_fs::app_path::{AppName, AppPath, AppPathBuf, PathArithmetic};
use cmdr_fs::entry::FileEntry;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::metadata::{CarriedMetadata, MetadataReport};
use cmdr_fs::testing::TestDir;
use cmdr_fs::volume::host::VolumeHost;
use cmdr_fs::volume::{
    DirectoryCreation, EntryKind, InMemoryVolume, ListingProgress, StreamLength, StreamWriteProgress, StreamWritten,
    Volume, VolumeError, VolumeReadStream, WriteMode,
};
use cmdr_local::LocalVolume;
use unicode_normalization::UnicodeNormalization;

use super::copy::copy_volumes_with_progress;
use super::transfer_error::WriteFailure;
use crate::event_sinks::CollectorEventSink;
use crate::host::OperationEventSink;
use crate::state::WriteOperationState;
use crate::testing::TestOperations;
use crate::transfer::conflict_responder_test_support::ConflictResponderSink;
use crate::types::{ConflictResolution, VolumeCopyConfig};

/// The date every file and folder outside the destination has, long ago enough that
/// anything touching one shows.
const OLD: Duration = Duration::from_secs(1_000_000_000);

/// A scratch folder: the archive, `out/` to extract into, and `outside/`, which hostile
/// links lead to.
pub(crate) struct Scene {
    pub(crate) dir: TestDir,
    pub(crate) archive: PathBuf,
    pub(crate) format: LinksFormat,
}

impl Scene {
    pub(crate) fn new(format: LinksFormat, items: &[LinkItem<'_>]) -> Self {
        let dir = TestDir::new("archive-links");
        for folder in ["out", "outside/sub"] {
            std::fs::create_dir_all(dir.join(folder)).expect("a folder");
        }
        std::fs::write(dir.join("outside/file"), "outside").expect("write");
        std::fs::write(dir.join("outside/sub/file"), "outside").expect("write");
        for old in ["outside/file", "outside/sub/file", "outside/sub", "outside"] {
            let file = std::fs::File::open(dir.join(old)).expect("open");
            file.set_modified(std::time::UNIX_EPOCH + OLD).expect("date");
        }
        let archive = dir.join(format.file_name());
        std::fs::write(&archive, links_archive(format, items)).expect("write the archive");
        Self { dir, archive, format }
    }

    pub(crate) fn out(&self, path: &str) -> PathBuf {
        self.dir.join("out").join(path)
    }

    /// The archive as the volume a copy reads.
    pub(crate) fn source(&self) -> Arc<dyn Volume> {
        let parent: Arc<dyn Volume> = Arc::new(InMemoryVolume::new("parent").with_local_fs_access());
        Arc::new(ArchiveVolume::new_at(
            parent,
            crate::testing::app_path_of(&self.archive),
            format_for_name(self.format.file_name()).expect("a known name"),
            VolumeHost::detached(),
        ))
    }

    /// `out/` on the real disk.
    pub(crate) fn disk(&self) -> Arc<LocalVolume> {
        Arc::new(LocalVolume::local_folder(
            "out",
            self.dir.join("out"),
            crate::host::testing::pane_order_host(),
        ))
    }

    /// Copies `inner` paths (`""` is the whole archive, as a folder) into `out/` through
    /// `dest`, every clash settled by `policy`; a prompt is answered Overwrite, for all.
    pub(crate) async fn copy(&self, inner: &[&str], dest: Arc<dyn Volume>, policy: ConflictResolution) -> Ran {
        let engine = TestOperations::new();
        let state = Arc::new(engine.new_operation_state(Duration::ZERO));
        let events = Arc::new(ConflictResponderSink::new(&state, ConflictResolution::Overwrite, true));
        let sink: Arc<dyn OperationEventSink> = Arc::clone(&events) as _;
        let result = self.copy_with(inner, dest, policy, &state, sink).await;
        Ran { result, events }
    }

    /// [`Self::copy`] with the operation's state and sink the caller's.
    pub(crate) async fn copy_with(
        &self,
        inner: &[&str],
        dest: Arc<dyn Volume>,
        policy: ConflictResolution,
        state: &Arc<WriteOperationState>,
        events: Arc<dyn OperationEventSink>,
    ) -> Result<(), WriteFailure> {
        self.copy_as("archive-links-op", inner, dest, policy, state, events)
            .await
    }

    /// [`Self::copy_with`] as the operation `id`, for one with a row in the history.
    pub(crate) async fn copy_as(
        &self,
        id: &str,
        inner: &[&str],
        dest: Arc<dyn Volume>,
        policy: ConflictResolution,
        state: &Arc<WriteOperationState>,
        events: Arc<dyn OperationEventSink>,
    ) -> Result<(), WriteFailure> {
        let sources: Vec<PathBuf> = inner
            .iter()
            .map(|inner| match *inner {
                "" => self.archive.clone(),
                inner => self.archive.join(inner),
            })
            .collect();
        let config = VolumeCopyConfig {
            conflict_resolution: policy,
            progress_interval_ms: 0,
            ..VolumeCopyConfig::default()
        };
        copy_volumes_with_progress(
            events,
            id,
            state,
            self.source(),
            &crate::testing::app_paths_of(&sources),
            dest,
            &crate::testing::app_path_of(Path::new("/")),
            &config,
        )
        .await
    }

    /// Everything beside `out/`: what no extract may touch, however the archive is made.
    pub(crate) fn around(&self) -> Vec<Seen> {
        let mut seen = Vec::new();
        for entry in std::fs::read_dir(&*self.dir).expect("list") {
            let name = entry.expect("an entry").file_name();
            if name != "out" {
                look(&self.dir, name.as_ref(), &mut seen);
            }
        }
        seen.sort_by(|a, b| a.path.cmp(&b.path));
        seen
    }
}

/// How a copy went.
pub(crate) struct Ran {
    pub(crate) result: Result<(), WriteFailure>,
    pub(crate) events: Arc<ConflictResponderSink>,
}

impl Ran {
    pub(crate) fn events(&self) -> &CollectorEventSink {
        &self.events.inner
    }

    /// How many items the completion says were left out, and the typed reasons.
    pub(crate) fn skipped(&self) -> (usize, Vec<(cmdr_operation_log::types::SkipReason, usize)>) {
        self.result.as_ref().expect("the copy finished");
        let complete = self.events().complete.lock_ignore_poison();
        let complete = complete.last().expect("a completion");
        let reasons = complete.skip_reasons.iter().map(|r| (r.reason, r.count)).collect();
        (complete.files_skipped, reasons)
    }

    /// The names of the sources a move out would drop from the archive.
    pub(crate) fn landed_clean(&self) -> Vec<String> {
        let clean = self.events().landed_clean.lock_ignore_poison();
        clean
            .iter()
            .map(|path| path.file_name().expect("a name").wire().into_owned())
            .collect()
    }
}

/// One entry as it was, a link as itself.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Seen {
    pub(crate) path: PathBuf,
    mode: u32,
    modified: (i64, i64),
    contents: Option<Vec<u8>>,
    pub(crate) target: Option<PathBuf>,
}

fn look(root: &Path, at: &Path, seen: &mut Vec<Seen>) {
    let path = root.join(at);
    let meta = std::fs::symlink_metadata(&path).expect("stat");
    seen.push(Seen {
        path: at.to_path_buf(),
        mode: meta.permissions().mode(),
        modified: (meta.mtime(), meta.mtime_nsec()),
        contents: meta.is_file().then(|| std::fs::read(&path).expect("read")),
        target: meta.is_symlink().then(|| std::fs::read_link(&path).expect("readlink")),
    });
    if meta.is_dir() {
        let mut names: Vec<_> = std::fs::read_dir(&path)
            .expect("list")
            .map(|entry| entry.expect("an entry").file_name())
            .collect();
        names.sort();
        for name in names {
            look(root, &at.join(name), seen);
        }
    }
}

/// Every entry under `folder` by its path there, a link with its target.
pub(crate) fn tree(folder: &Path) -> Vec<(String, Option<PathBuf>)> {
    let mut seen = Vec::new();
    look(folder, Path::new(""), &mut seen);
    seen.into_iter()
        .filter(|seen| !seen.path.as_os_str().is_empty())
        .map(|seen| (seen.path.to_string_lossy().into_owned(), seen.target))
        .collect()
}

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
