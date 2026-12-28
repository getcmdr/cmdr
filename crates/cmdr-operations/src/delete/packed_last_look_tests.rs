//! "Move into the archive" on a server without a trash asks about each original again right
//! before it goes: one saved after its folder was listed stays.

use cmdr_fs::testing::test_volume_id;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use cmdr_fs::app_path;
use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::entry::{FileEntry, ListedNode};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::volume::{InMemoryVolume, ListingProgress, Volume, VolumeError, XattrNames};
use tokio_util::sync::CancellationToken;

use super::packed_sweep_tests::{ActOn, Cell, REMOTE, an_hour_ago, counts, posix, unix, went_and_kept};

/// How a server takes requests, and what its dates say.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    /// Many requests side by side, as most servers.
    SideBySide,
    /// One request at a time, as a share with its setting at 1.
    OneByOne,
    /// One request at a time, and a stat lists the whole folder, as on a phone.
    Phone,
    /// Many files in one delete, and a date in its listings that its stats don't give, as an
    /// object store: the upload, half an hour after the file's own.
    ObjectStore,
}

/// Where a server numbers its files. A save by rename gives the name a new number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Numbers {
    Nowhere,
    /// As SMB does.
    InListings,
    /// As NFS does.
    Everywhere,
}

/// The moment of a delete at which someone else saves `saved.txt`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Moment {
    /// The server has answered a listing.
    Listed,
    /// The server is asked what the files wear, once their dates are known.
    AskedWhatTheyWear,
    /// The first file is gone.
    FirstDelete,
}

/// A server with `/docs` on it, where someone saves over `/docs/saved.txt` at one [`Moment`]: a
/// file of the same length, dated `later` seconds after the one it replaces.
struct SharedServer {
    inner: Arc<InMemoryVolume>,
    kind: Kind,
    numbers: Numbers,
    due: Mutex<Option<(Moment, u64)>>,
    saved: Mutex<bool>,
}

impl SharedServer {
    /// Every file in `/docs` holds `old!` since an hour ago.
    async fn on(cell: &Cell, kind: Kind, numbers: Numbers) -> Arc<Self> {
        let inner = InMemoryVolume::new("Testnas").with_lane_key("test-server-lane");
        let inner = Arc::new(match kind {
            Kind::SideBySide => inner.with_remote_window(4),
            Kind::OneByOne | Kind::Phone => inner.with_remote_window(1),
            Kind::ObjectStore => inner.with_object_store_renames(),
        });
        inner.create_directory(app_path!("/docs")).await.expect("mkdir");
        for name in ["a.txt", "saved.txt", "z.txt"] {
            inner.create_file(&in_docs(name), b"old!").await.expect("seed");
            inner.set_modified_at(&*in_docs(name), Some(unix(an_hour_ago())));
        }
        let server = Arc::new(Self {
            inner,
            kind,
            numbers,
            due: Mutex::default(),
            saved: Mutex::default(),
        });
        cell.engine
            .volumes()
            .register(&test_volume_id(REMOTE), Arc::clone(&server) as Arc<dyn Volume>);
        server
    }

    fn save_at(&self, moment: Moment, later: u64) {
        *self.due.lock_ignore_poison() = Some((moment, later));
    }

    async fn reached(&self, moment: Moment) {
        let due = self.due.lock_ignore_poison().take_if(|(at, _)| *at == moment);
        let Some((_, later)) = due else { return };
        let path = in_docs("saved.txt");
        // One that went first is nobody's to save over.
        if let Ok(old) = self.inner.get_metadata(&path).await {
            let dated = old.modified_at.expect("a date") + later;
            self.inner.replace_file_from_outside(&path, b"new!".to_vec(), dated);
            *self.saved.lock_ignore_poison() = true;
        }
    }

    fn numbered(&self, mut row: FileEntry, says: bool) -> FileEntry {
        let replaced = *self.saved.lock_ignore_poison() && &*row.name.wire() == "saved.txt";
        row.node_id = says.then_some(ListedNode::InFolder(if replaced { 2 } else { 1 }));
        row
    }

    async fn content(&self, name: &str) -> Option<Vec<u8>> {
        let mut stream = self.inner.open_read_stream(&in_docs(name)).await.ok()?;
        let mut bytes = Vec::new();
        while let Some(chunk) = stream.next_chunk().await {
            bytes.extend(chunk.expect("read"));
        }
        Some(bytes)
    }
}

crate::forward_volume_methods!(impl Volume for SharedServer, inner => every_other_method {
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
            let mut rows = self.inner.list_directory(path, on_progress).await?;
            for row in &mut rows {
                *row = self.numbered(row.clone(), self.numbers != Numbers::Nowhere);
                if self.kind == Kind::ObjectStore {
                    row.modified_at = row.modified_at.map(|date| date + 1800);
                }
            }
            self.reached(Moment::Listed).await;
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
            let row = self.inner.get_metadata(path).await?;
            Ok(self.numbered(row, self.numbers == Numbers::Everywhere))
        })
    }
    fn list_xattrs_many<'a>(
        &'a self,
        paths: &'a [AppPathBuf],
    ) -> Pin<Box<dyn Future<Output = Vec<XattrNames>> + Send + 'a>> {
        Box::pin(async move {
            let names = self.inner.list_xattrs_many(paths).await;
            self.reached(Moment::AskedWhatTheyWear).await;
            names
        })
    }
    fn delete<'a>(&'a self, path: &'a AppPath) -> Pin<Box<dyn Future<Output = Result<(), VolumeError>> + Send + 'a>> {
        Box::pin(async move {
            let gone = self.inner.delete(path).await;
            self.reached(Moment::FirstDelete).await;
            gone
        })
    }
    fn delete_with_cancel<'a>(
        &'a self,
        path: &'a AppPath,
        _cancel: Option<&'a CancellationToken>,
    ) -> Pin<Box<dyn Future<Output = Result<(), VolumeError>> + Send + 'a>> {
        self.delete(path)
    }
});

fn in_docs(name: &str) -> AppPathBuf {
    posix(&format!("/docs/{name}"))
}

/// The delete lists the folder, and then someone saves one of its files, as long as the old one.
/// That file stays with its folder, and every other one goes. On a server that numbers its files,
/// even when the new date falls on the step the old one was on.
#[tokio::test]
async fn a_file_saved_after_its_folder_was_listed_stays() {
    for (kind, numbers, later) in [
        (Kind::SideBySide, Numbers::Nowhere, 1),
        (Kind::SideBySide, Numbers::InListings, 1),
        (Kind::SideBySide, Numbers::Everywhere, 0),
        (Kind::OneByOne, Numbers::Nowhere, 1),
        (Kind::OneByOne, Numbers::Everywhere, 0),
        (Kind::Phone, Numbers::Nowhere, 1),
        (Kind::ObjectStore, Numbers::Nowhere, 1),
    ] {
        for moment in [Moment::Listed, Moment::AskedWhatTheyWear] {
            let what = format!("{kind:?}, numbers {numbers:?}, {moment:?}");
            let cell = Cell::new();
            let server = SharedServer::on(&cell, kind, numbers).await;
            let sources = [posix("/docs")];
            let packed_by = cell.compress(REMOTE, &sources, &ActOn::quiet()).await;
            server.save_at(moment, later);

            let done = cell.delete(REMOTE, &sources, &packed_by).await;

            assert!(*server.saved.lock_ignore_poison(), "{what}: precondition: it was saved");
            assert_eq!(
                server.content("saved.txt").await.as_deref(),
                Some(&b"new!"[..]),
                "{what}"
            );
            assert_eq!(server.content("a.txt").await, None, "{what}: an untouched file goes");
            assert_eq!(server.content("z.txt").await, None, "{what}: an untouched file goes");
            assert_eq!(went_and_kept(&done), (2, 1), "{what}");
            assert_eq!(counts(done.appeared_during_move), (0, 1, 0), "{what}");
        }
    }
}

/// Files picked by themselves have no folder that's listed, and are asked again all the same.
#[tokio::test]
async fn a_picked_file_saved_after_its_first_look_stays() {
    for kind in [Kind::SideBySide, Kind::OneByOne, Kind::Phone, Kind::ObjectStore] {
        let cell = Cell::new();
        let server = SharedServer::on(&cell, kind, Numbers::Nowhere).await;
        let sources = [in_docs("saved.txt"), in_docs("a.txt")];
        let packed_by = cell.compress(REMOTE, &sources, &ActOn::quiet()).await;
        server.save_at(Moment::AskedWhatTheyWear, 1);

        let done = cell.delete(REMOTE, &sources, &packed_by).await;

        assert_eq!(
            server.content("saved.txt").await.as_deref(),
            Some(&b"new!"[..]),
            "{kind:?}"
        );
        assert_eq!(server.content("a.txt").await, None, "{kind:?}: an untouched file goes");
        assert_eq!(counts(done.appeared_during_move), (0, 1, 0), "{kind:?}");
    }
}

/// The listing is good for seconds, and a delete of many files takes longer than that. So each
/// file is asked at its own turn, ❌ never all of them before the first one goes.
#[tokio::test]
async fn a_file_saved_while_the_others_go_stays() {
    let cell = Cell::new();
    let server = SharedServer::on(&cell, Kind::OneByOne, Numbers::Nowhere).await;
    let sources = [posix("/docs")];
    let packed_by = cell.compress(REMOTE, &sources, &ActOn::quiet()).await;
    // They go by name, so `a.txt` is the first.
    server.save_at(Moment::FirstDelete, 1);

    cell.delete(REMOTE, &sources, &packed_by).await;

    assert!(
        *server.saved.lock_ignore_poison(),
        "precondition: it was still there to save"
    );
    assert_eq!(server.content("saved.txt").await.as_deref(), Some(&b"new!"[..]));
}

/// ❗ On a server that numbers nothing, two saves on one step of its clock look the same. A file
/// that was that young when it was packed can't show the second one, so it stays whatever the
/// last look says.
#[tokio::test]
async fn a_file_saved_twice_on_one_step_of_the_clock_stays() {
    let cell = Cell::new();
    let server = SharedServer::on(&cell, Kind::SideBySide, Numbers::Nowhere).await;
    server
        .inner
        .set_modified_at(&*in_docs("saved.txt"), Some(unix(std::time::SystemTime::now())));
    let sources = [posix("/docs")];
    let packed_by = cell.compress(REMOTE, &sources, &ActOn::quiet()).await;
    server.save_at(Moment::Listed, 0);

    let done = cell.delete(REMOTE, &sources, &packed_by).await;

    assert_eq!(server.content("saved.txt").await.as_deref(), Some(&b"new!"[..]));
    assert_eq!(server.content("a.txt").await, None, "an untouched file goes");
    assert_eq!(counts(done.appeared_during_move), (0, 0, 1));
}

/// A server that won't answer for one file leaves that file, and the delete goes on.
#[tokio::test]
async fn a_file_its_server_wont_answer_for_stays() {
    let cell = Cell::new();
    let server = SharedServer::on(&cell, Kind::SideBySide, Numbers::Nowhere).await;
    let sources = [posix("/docs")];
    let packed_by = cell.compress(REMOTE, &sources, &ActOn::quiet()).await;
    server.inner.set_stat_failing(&*in_docs("saved.txt"));

    let done = cell.delete(REMOTE, &sources, &packed_by).await;

    assert!(server.content("saved.txt").await.is_some());
    assert_eq!(server.content("a.txt").await, None, "an untouched file goes");
    assert_eq!(counts(done.appeared_during_move), (0, 0, 1));
}

/// The last look never keeps a file nobody touched, whatever a server's listings say that its
/// stats don't.
#[tokio::test]
async fn an_untouched_folder_goes_whole_on_every_kind_of_server() {
    for kind in [Kind::SideBySide, Kind::OneByOne, Kind::Phone, Kind::ObjectStore] {
        for numbers in [Numbers::Nowhere, Numbers::InListings, Numbers::Everywhere] {
            let cell = Cell::new();
            let server = SharedServer::on(&cell, kind, numbers).await;
            let sources = [posix("/docs")];
            let packed_by = cell.compress(REMOTE, &sources, &ActOn::quiet()).await;

            let done = cell.delete(REMOTE, &sources, &packed_by).await;

            let what = format!("{kind:?}, numbers {numbers:?}");
            assert!(!server.inner.exists(app_path!("/docs")).await, "{what}");
            assert_eq!((done.files_processed, done.bytes_processed), (3, 12), "{what}");
            assert_eq!(counts(done.appeared_during_move), (0, 0, 0), "{what}");
        }
    }
}
