//! A move between two volumes asks about each original once more right before it goes: one saved
//! while the others went holds its new bytes nowhere else, so it stays (#2531).

use std::future::Future;
use std::pin::Pin;
use std::sync::Mutex;
use std::time::Duration;

use super::*;
use crate::event_sinks::CollectorEventSink;
use crate::removal::{Stamp, StillThe};
use crate::testing::{TestOperations, app_path_buf, app_path_bufs};
use crate::types::AppearedDuringMove;
use cmdr_fs::entry::{FileEntry, ListedNode};
use cmdr_fs::volume::{InMemoryVolume, ListingProgress};
use tokio_util::sync::CancellationToken;

const DATED: u64 = 1_700_000_000;
const FILES: [&str; 3] = ["/docs/a.txt", "/docs/b.txt", "/docs/c.txt"];

/// How a server answers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    /// It numbers its files everywhere, as NFS does. A save by rename gives the name a new number.
    Numbered,
    /// It numbers them in its listings alone, as SMB does.
    NumberedInListings,
    /// It numbers nothing.
    Plain,
    /// Many files in one delete, and another date in its listings than in its stats.
    ObjectStore,
    /// A stat costs a listing of the whole folder, but one file can be asked about by its number.
    Phone,
}

/// The moment someone else saves over an original.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Moment {
    /// The sweep has listed the folder and is told so.
    SweepListed,
    /// The first original is gone.
    FirstDelete,
}

/// A source with three files in `/docs`, where someone saves over one that's still there at one
/// [`Moment`]: a file of the same length, dated `later` seconds after the old one.
struct SharedSource {
    inner: Arc<InMemoryVolume>,
    kind: Kind,
    due: Mutex<Option<(Moment, u64)>>,
    saved: Mutex<Option<AppPathBuf>>,
    listings: Mutex<usize>,
    stats: Mutex<usize>,
}

impl SharedSource {
    async fn new(kind: Kind) -> Arc<Self> {
        let inner = InMemoryVolume::new("Testnas").with_space_info(10_000_000, 10_000_000);
        let inner = match kind {
            Kind::ObjectStore => inner.with_object_store_renames(),
            _ => inner,
        };
        inner.create_directory(&app_path_buf("/docs")).await.expect("mkdir");
        for path in FILES {
            inner.create_file(&app_path_buf(path), b"old!").await.expect("seed");
            inner.set_modified_at(&app_path_buf(path), Some(DATED));
        }
        Arc::new(Self {
            inner: Arc::new(inner),
            kind,
            due: Mutex::default(),
            saved: Mutex::default(),
            listings: Mutex::default(),
            stats: Mutex::default(),
        })
    }

    async fn reached(&self, moment: Moment) {
        let due = self.due.lock_ignore_poison().take_if(|(at, _)| *at == moment);
        let Some((_, later)) = due else { return };
        for path in FILES.map(app_path_buf) {
            if self.inner.exists(&path).await {
                self.inner
                    .replace_file_from_outside(&path, b"new!".to_vec(), DATED + later);
                *self.saved.lock_ignore_poison() = Some(path);
                return;
            }
        }
    }

    fn numbered(&self, mut row: FileEntry, path: &AppPath, listed: bool) -> FileEntry {
        let numbers = self.kind == Kind::Numbered || (listed && self.kind == Kind::NumberedInListings);
        let replaced = self.saved.lock_ignore_poison().as_deref() == Some(path);
        row.node_id = numbers.then_some(ListedNode::InFolder(if replaced { 2 } else { 1 }));
        if listed && self.kind == Kind::ObjectStore {
            row.modified_at = row.modified_at.map(|date| date + 1_800);
        }
        row
    }

    async fn content(&self, path: &AppPath) -> Option<Vec<u8>> {
        let mut stream = self.inner.open_read_stream(path).await.ok()?;
        let mut bytes = Vec::new();
        while let Some(chunk) = stream.next_chunk().await {
            bytes.extend(chunk.expect("read"));
        }
        Some(bytes)
    }

    /// What's left of [`FILES`].
    async fn left(&self) -> Vec<&'static str> {
        let mut left = Vec::new();
        for path in FILES {
            if self.inner.exists(&app_path_buf(path)).await {
                left.push(path);
            }
        }
        left
    }
}

crate::forward_volume_methods!(impl Volume for SharedSource, inner => every_other_method {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn stat_lists_the_parent(&self) -> bool {
        self.kind == Kind::Phone
    }
    fn list_directory<'a>(
        &'a self,
        path: &'a AppPath,
        on_progress: Option<&'a (dyn Fn(ListingProgress) + Sync)>,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<FileEntry>, VolumeError>> + Send + 'a>> {
        Box::pin(async move {
            let rows = self.inner.list_directory(path, on_progress).await?;
            let rows = rows
                .into_iter()
                .map(|row| {
                    let path = row.path.as_app_path().to_owned();
                    self.numbered(row, &path, true)
                })
                .collect();
            let nth = {
                let mut listings = self.listings.lock_ignore_poison();
                *listings += 1;
                *listings
            };
            // The copy walk's own listing comes first.
            if nth == 2 {
                self.reached(Moment::SweepListed).await;
            }
            Ok(rows)
        })
    }
    fn list_directory_with_cancel<'a>(
        &'a self,
        path: &'a AppPath,
        on_progress: Option<&'a (dyn Fn(ListingProgress) + Sync)>,
        _cancel: Option<&'a CancellationToken>,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<FileEntry>, VolumeError>> + Send + 'a>> {
        self.list_directory(path, on_progress)
    }
    fn list_directory_as_source<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<FileEntry>, VolumeError>> + Send + 'a>> {
        self.list_directory(path, None)
    }
    fn list_files_again<'a>(
        &'a self,
        dir: &'a AppPath,
        _files: &'a [AppPathBuf],
    ) -> Pin<Box<dyn Future<Output = Result<Vec<FileEntry>, VolumeError>> + Send + 'a>> {
        self.list_directory(dir, None)
    }
    fn get_metadata<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<FileEntry, VolumeError>> + Send + 'a>> {
        Box::pin(async move {
            *self.stats.lock_ignore_poison() += 1;
            let row = self.inner.get_metadata(path).await?;
            Ok(self.numbered(row, path, false))
        })
    }
    fn delete<'a>(&'a self, path: &'a AppPath) -> Pin<Box<dyn Future<Output = Result<(), VolumeError>> + Send + 'a>> {
        Box::pin(async move {
            let gone = self.inner.delete(path).await;
            self.reached(Moment::FirstDelete).await;
            gone
        })
    }
    fn delete_files<'a>(
        &'a self,
        paths: &'a [AppPathBuf],
    ) -> Pin<Box<dyn Future<Output = Vec<Result<(), VolumeError>>> + Send + 'a>> {
        Box::pin(async move {
            let mut answers = Vec::new();
            for path in paths {
                answers.push(self.delete(path).await);
            }
            answers
        })
    }
});

/// Moves `picked` to another volume, and answers what the completion says stayed.
async fn move_away(source: &Arc<SharedSource>, picked: &[&str]) -> Option<AppearedDuringMove> {
    move_volume_away(Arc::clone(source) as Arc<dyn Volume>, picked).await
}

async fn move_volume_away(source: Arc<dyn Volume>, picked: &[&str]) -> Option<AppearedDuringMove> {
    let engine = TestOperations::new();
    let mut state = engine.new_operation_state(Duration::ZERO);
    // One batch, so every original goes after every copy.
    state.barriers = cmdr_fs::durable::DeviceBarriers::with_interval(Duration::MAX);
    let events = Arc::new(CollectorEventSink::new());
    let dest = Arc::new(InMemoryVolume::new("Dest").with_space_info(10_000_000, 10_000_000));
    move_volumes_with_progress(
        events.clone(),
        &OperationId::from_wire("op-last-look"),
        &Arc::new(state),
        source,
        &app_path_bufs(picked.iter().copied()),
        dest as Arc<dyn Volume>,
        &app_path_buf("/"),
        &VolumeCopyConfig::default(),
    )
    .await
    .expect("the move completes");
    let complete = events.complete.lock_ignore_poison();
    complete[0].appeared_during_move.clone()
}

/// ❗ #2531: on a server that numbers its files even a save of the same length, on the date step the
/// old one was on, is seen.
#[tokio::test(start_paused = true)]
async fn a_file_saved_while_the_others_go_stays() {
    for (kind, moment, later) in [
        (Kind::Numbered, Moment::FirstDelete, 0),
        (Kind::Numbered, Moment::SweepListed, 0),
        (Kind::NumberedInListings, Moment::FirstDelete, 1),
        (Kind::Plain, Moment::FirstDelete, 1),
        (Kind::Plain, Moment::SweepListed, 1),
        (Kind::ObjectStore, Moment::SweepListed, 1),
        (Kind::Phone, Moment::FirstDelete, 1),
        (Kind::Phone, Moment::SweepListed, 1),
    ] {
        let what = format!("{kind:?}, {moment:?}, {later} s later");
        let source = SharedSource::new(kind).await;
        *source.due.lock_ignore_poison() = Some((moment, later));

        let stayed = move_away(&source, &["/docs"]).await;

        let saved = source.saved.lock_ignore_poison().clone();
        let saved = saved.unwrap_or_else(|| panic!("{what}: precondition: someone saved"));
        assert_eq!(source.content(&saved).await.as_deref(), Some(&b"new!"[..]), "{what}");
        assert_eq!(source.left().await.len(), 1, "{what}: the untouched ones go");
        let stayed = stayed.unwrap_or_else(|| panic!("{what}: the kept one is news"));
        assert_eq!((stayed.changed_count, stayed.unproven_count), (1, 0), "{what}");
    }
}

/// The last look keeps nothing that nobody touched.
#[tokio::test(start_paused = true)]
async fn an_untouched_folder_goes_whole_from_every_kind_of_source() {
    for kind in [
        Kind::Numbered,
        Kind::NumberedInListings,
        Kind::Plain,
        Kind::ObjectStore,
        Kind::Phone,
    ] {
        let source = SharedSource::new(kind).await;

        let stayed = move_away(&source, &["/docs"]).await;

        assert!(!source.inner.exists(&app_path_buf("/docs")).await, "{kind:?}");
        assert!(stayed.is_none(), "{kind:?}: {stayed:?}");
        // One listing answers for a whole batch. Everything else is asked about each file once.
        let looks = if kind == Kind::ObjectStore { 0 } else { FILES.len() };
        assert_eq!(*source.stats.lock_ignore_poison(), looks, "{kind:?}");
    }
}

/// A server that won't answer for one file leaves that file, and the sweep goes on.
#[tokio::test(start_paused = true)]
async fn a_file_its_server_wont_answer_for_stays() {
    for kind in [Kind::Plain, Kind::Phone] {
        let source = SharedSource::new(kind).await;
        source.inner.set_stat_failing(&app_path_buf("/docs/b.txt"));

        let stayed = move_away(&source, &["/docs"]).await.expect("the kept one is news");

        assert_eq!(source.left().await, ["/docs/b.txt"], "{kind:?}");
        assert_eq!((stayed.changed_count, stayed.unproven_count), (0, 1), "{kind:?}");
    }
}

/// ❗ Without a date nothing shows a save of the same length, so nothing says that the file is still
/// what was copied. It stays, in a folder and picked by itself.
#[tokio::test(start_paused = true)]
async fn a_file_without_a_date_stays() {
    for (picked, left) in [("/docs", 1), ("/docs/b.txt", 3)] {
        let source = SharedSource::new(Kind::Plain).await;
        source.inner.set_modified_at(&app_path_buf("/docs/b.txt"), None);

        let stayed = move_away(&source, &[picked]).await.expect("the kept one is news");

        assert!(source.inner.exists(&app_path_buf("/docs/b.txt")).await, "{picked}");
        assert_eq!(source.left().await.len(), left, "{picked}: the dated ones go");
        assert_eq!((stayed.changed_count, stayed.unproven_count), (0, 1), "{picked}");
        assert_eq!(stayed.folder_name, "docs", "{picked}");
    }
}

/// A folder's link on a server, pointed elsewhere once the move has read what it led to.
struct LinkedSource {
    inner: Arc<InMemoryVolume>,
    /// When the link is pointed elsewhere, if ever.
    due: Mutex<Option<LinkMoment>>,
    /// Somebody takes the link away then, and points it nowhere.
    only_taken: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LinkMoment {
    /// The move has copied what it leads to.
    Copied,
    /// The folder is listed for the sweep, and the slow delete of a neighbor's file is over.
    NeighborWent,
}

const LINK: &str = "/docs/link.txt";

impl LinkedSource {
    async fn new(due: Option<LinkMoment>) -> Arc<Self> {
        let inner = InMemoryVolume::new("Testnas")
            .with_space_info(10_000_000, 10_000_000)
            .with_links();
        for folder in ["/docs", "/docs/inner"] {
            inner.create_directory(&app_path_buf(folder)).await.expect("mkdir");
        }
        for file in ["/target.txt", "/docs/inner/a.txt"] {
            inner.create_file(&app_path_buf(file), b"text").await.expect("seed");
        }
        let link = app_path_buf(LINK);
        inner
            .create_symlink(&link, std::path::Path::new("/target.txt"))
            .await
            .expect("link");
        inner.set_modified_at(&link, Some(DATED));
        Arc::new(Self {
            inner: Arc::new(inner),
            due: Mutex::new(due),
            only_taken: false,
        })
    }

    async fn reached(&self, moment: LinkMoment) {
        if self.due.lock_ignore_poison().take_if(|due| *due == moment).is_none() {
            return;
        }
        let link = app_path_buf(LINK);
        self.inner.delete(&link).await.expect("the old link goes");
        if self.only_taken {
            return;
        }
        self.inner
            .create_symlink(&link, std::path::Path::new("/elsewhere.txt"))
            .await
            .expect("the new one");
        self.inner.set_modified_at(&link, Some(DATED + 1));
    }
}

crate::forward_volume_methods!(impl Volume for LinkedSource, inner => every_other_method {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    /// Follows the link, as SFTP's does.
    fn get_metadata<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<FileEntry, VolumeError>> + Send + 'a>> {
        Box::pin(async move {
            let target = app_path_buf("/target.txt");
            self.inner.get_metadata(if *path == *app_path_buf(LINK) { &target } else { path }).await
        })
    }
    fn open_read_stream_for_copy<'a>(
        &'a self,
        path: &'a AppPath,
        size_hint: Option<u64>,
        ask: cmdr_fs::metadata::MetadataAsk,
    ) -> Pin<Box<dyn Future<Output = Result<Box<dyn cmdr_fs::volume::VolumeReadStream>, VolumeError>> + Send + 'a>> {
        Box::pin(async move {
            if *path != *app_path_buf(LINK) {
                return self.inner.open_read_stream_for_copy(path, size_hint, ask).await;
            }
            let read = self.inner.open_read_stream(&app_path_buf("/target.txt")).await;
            self.reached(LinkMoment::Copied).await;
            read
        })
    }
    fn delete<'a>(&'a self, path: &'a AppPath) -> Pin<Box<dyn Future<Output = Result<(), VolumeError>> + Send + 'a>> {
        Box::pin(async move {
            let gone = self.inner.delete(path).await;
            if *path == *app_path_buf("/docs/inner/a.txt") {
                // allowed-test-sleep: these tests run on tokio's paused clock, so it takes no time
                tokio::time::sleep(Duration::from_secs(6)).await;
                self.reached(LinkMoment::NeighborWent).await;
            }
            gone
        })
    }
    fn delete_files<'a>(
        &'a self,
        paths: &'a [AppPathBuf],
    ) -> Pin<Box<dyn Future<Output = Vec<Result<(), VolumeError>>> + Send + 'a>> {
        Box::pin(async move {
            let mut answers = Vec::new();
            for path in paths {
                answers.push(self.delete(path).await);
            }
            answers
        })
    }
});

/// A link in a moved folder is held to its stamp, as a picked one is: whoever points it elsewhere
/// meanwhile has the new place written nowhere else. Its own row says so, never a stat, which may
/// answer for what it leads to.
#[tokio::test(start_paused = true)]
async fn a_folders_link_pointed_elsewhere_meanwhile_stays() {
    for moment in [LinkMoment::Copied, LinkMoment::NeighborWent] {
        let source = LinkedSource::new(Some(moment)).await;

        let stayed = move_volume_away(Arc::clone(&source) as Arc<dyn Volume>, &["/docs"]).await;

        assert!(source.due.lock_ignore_poison().is_none(), "{moment:?}: precondition");
        let link = source
            .inner
            .read_link_target(&app_path_buf(LINK))
            .await
            .expect("it stays");
        assert_eq!(link, Some(std::path::PathBuf::from("/elsewhere.txt")), "{moment:?}");
        assert_eq!(stayed.map(|left| left.changed_count), Some(1), "{moment:?}");
    }
}

#[tokio::test(start_paused = true)]
async fn a_folders_link_nobody_touched_goes_with_it() {
    let source = LinkedSource::new(None).await;
    let stayed = move_volume_away(Arc::clone(&source) as Arc<dyn Volume>, &["/docs"]).await;
    assert!(stayed.is_none(), "{stayed:?}");
    assert!(!source.inner.exists(&app_path_buf("/docs")).await);
    assert!(
        source.inner.exists(&app_path_buf("/target.txt")).await,
        "what it led to is no original"
    );
}

/// Somebody took the link while a neighbor's file went: nothing of it is left to delete, and the
/// move is done with it, as with a file that's gone.
#[tokio::test(start_paused = true)]
async fn a_folders_link_somebody_took_meanwhile_is_no_problem() {
    let source = LinkedSource::new(Some(LinkMoment::NeighborWent)).await;
    let mut source = Arc::into_inner(source).expect("nobody else has it");
    source.only_taken = true;
    let source = Arc::new(source);

    let stayed = move_volume_away(Arc::clone(&source) as Arc<dyn Volume>, &["/docs"]).await;

    assert!(source.due.lock_ignore_poison().is_none(), "precondition");
    assert!(stayed.is_none(), "{stayed:?}");
    assert!(!source.inner.exists(&app_path_buf("/docs")).await);
}

/// Moves the local folder `folder` to another volume, and answers what the completion says stayed.
async fn move_local_folder(folder: &std::path::Path) -> Option<AppearedDuringMove> {
    let engine = TestOperations::new();
    let mut state = engine.new_operation_state(Duration::ZERO);
    state.barriers = cmdr_fs::durable::DeviceBarriers::with_interval(Duration::MAX);
    let events = Arc::new(CollectorEventSink::new());
    let source = cmdr_local::LocalVolume::local_folder(
        "Source",
        folder.parent().expect("the folder has a parent"),
        crate::host::testing::pane_order_host(),
    );
    let dest = Arc::new(InMemoryVolume::new("Dest").with_space_info(10_000_000, 10_000_000));
    move_volumes_with_progress(
        events.clone(),
        &OperationId::from_wire("op-last-look-local"),
        &Arc::new(state),
        Arc::new(source) as Arc<dyn Volume>,
        &[crate::testing::app_path_of(folder)],
        dest as Arc<dyn Volume>,
        &app_path_buf("/"),
        &VolumeCopyConfig::default(),
    )
    .await
    .expect("the move completes");
    let complete = events.complete.lock_ignore_poison();
    complete[0].appeared_during_move.clone()
}

/// ❗ Two names of one file on a local disk: deleting the first leaves the second with one link
/// less, which is no save. It used to read as one, and the second original stayed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn hard_links_to_one_local_file_all_go() {
    let dir = cmdr_fs::testing::TestDir::new("last_look_hard_links");
    let folder = dir.join("docs");
    std::fs::create_dir_all(folder.join("inner")).expect("mkdir");
    std::fs::write(folder.join("a.txt"), b"one file").expect("seed");
    for link in ["b.txt", "inner/c.txt"] {
        std::fs::hard_link(folder.join("a.txt"), folder.join(link)).expect("link");
    }

    let stayed = move_local_folder(&folder).await;

    assert!(stayed.is_none(), "nobody touched them: {stayed:?}");
    assert!(!folder.exists());
}

/// A local file dated before 1970 has a date, though a row can't hold it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_local_file_dated_before_1970_goes() {
    let dir = cmdr_fs::testing::TestDir::new("last_look_before_1970");
    let folder = dir.join("docs");
    std::fs::create_dir(&folder).expect("mkdir");
    let old = std::fs::File::create(folder.join("old.txt")).expect("seed");
    old.set_modified(std::time::UNIX_EPOCH - Duration::from_secs(86_400))
        .expect("date it");
    drop(old);

    let stayed = move_local_folder(&folder).await;

    assert!(stayed.is_none(), "nobody touched it: {stayed:?}");
    assert!(!folder.exists());
}

/// ❗ The other name's delete can't hide a save by rename: the name holds another file then, and its
/// date here is the old one, to the second.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_hard_linked_file_replaced_by_another_one_reads_as_changed() {
    let dir = cmdr_fs::testing::TestDir::new("last_look_hard_link_replaced");
    let dated = std::time::UNIX_EPOCH + Duration::from_secs(DATED);
    let write = |name: &str, bytes: &[u8]| {
        let path = dir.join(name);
        std::fs::write(&path, bytes).expect("seed");
        let file = std::fs::File::options().write(true).open(&path).expect("open");
        file.set_modified(dated).expect("date it");
        path
    };
    let (a, b) = (write("a.txt", b"old!"), dir.join("b.txt"));
    std::fs::hard_link(&a, &b).expect("link");
    let volume = cmdr_local::LocalVolume::local_folder("Source", dir.join(""), crate::host::testing::pane_order_host());
    let path = crate::testing::app_path_of(&b);
    let row = volume.get_metadata(&path).await.expect("a row");
    // Windows numbers no file in its rows, however many names it has, so there a file saved with
    // its old size and date reads as the same, as one with a single name does everywhere.
    let numbered = row.inode.is_some();
    assert!(numbered || cfg!(windows), "a file with two names is numbered");
    let before = Stamp::of_source(&volume, &row);

    std::fs::remove_file(&a).expect("the other name goes");
    let row = volume.get_metadata(&path).await.expect("a row");
    let now = Stamp::of_source_since(&before, &volume, &path, &row).await;
    assert_eq!(before.compare(&now), StillThe::Same);

    std::fs::rename(write("new.txt", b"new!"), &b).expect("save by rename");
    let row = volume.get_metadata(&path).await.expect("a row");
    let now = Stamp::of_source_since(&before, &volume, &path, &row).await;
    let expected = if numbered { StillThe::Changed } else { StillThe::Same };
    assert_eq!(before.compare(&now), expected);
}
