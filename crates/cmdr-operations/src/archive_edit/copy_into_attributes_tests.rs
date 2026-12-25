//! A move INTO a zip deletes its originals for good, so one that wears something the zip doesn't
//! hold stays: tags, a comment, an icon, a resource fork, a flag, an extra data stream (#2311).
//! The same rule as "Move into the archive" (`delete/packed_attributes_tests.rs`), by the same
//! `archive_holds`.

use std::sync::atomic::{AtomicUsize, Ordering};

use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::metadata::DosAttributes;
use cmdr_fs::volume::{InMemoryVolume, VolumeError, XattrNames};

use super::test_support::*;

const TAGS: &str = "com.apple.metadata:_kMDItemUserTags";

/// A folder with the zip in it, and a `src` beside that for local originals.
struct Rig {
    engine: TestOperations,
    tmp: cmdr_fs::testing::TestDir,
    archive: PathBuf,
}

impl Rig {
    fn new(archive: &str) -> Self {
        let tmp = cmdr_fs::testing::TestDir::new("move_into_attributes");
        let archive = tmp.join(archive);
        write_multi_zip(&archive, &[("kept/placeholder.txt", b"x")]);
        std::fs::create_dir(tmp.join("src")).expect("mkdir");
        Self {
            engine: TestOperations::new(),
            tmp,
            archive,
        }
    }

    /// Where the original at `rel` is.
    fn src(&self, rel: &str) -> PathBuf {
        rel.split('/').fold(self.tmp.join("src"), |path, name| path.join(name))
    }

    fn write(&self, rel: &str, bytes: &[u8]) -> PathBuf {
        let path = self.src(rel);
        std::fs::create_dir_all(path.parent().expect("a parent")).expect("mkdir");
        std::fs::write(&path, bytes).expect("write");
        path
    }

    fn local(&self) -> Arc<dyn Volume> {
        Arc::new(cmdr_local::LocalVolume::local_folder(
            "src",
            self.tmp.join("src"),
            crate::host::testing::pane_order_host(),
        ))
    }

    /// Moves `sources` off `volume` into the zip and answers the completion.
    async fn move_in(&self, volume: Arc<dyn Volume>, sources: &[&str]) -> WriteCompleteEvent {
        let events = Arc::new(CollectorEventSink::new());
        let sources = sources
            .iter()
            .map(|source| crate::testing::start_native_of(&crate::testing::under_root(&*volume, source)))
            .collect();
        self.engine
            .route_archive_copy_into(
                Arc::clone(&events) as Arc<dyn OperationEventSink>,
                volume,
                sources,
                self.archive.clone(),
                unique_lane_id(),
                ConflictResolution::Overwrite,
                0,
                true,
                None,
                None,
            )
            .await
            .expect("start the move into the zip");
        wait_until_async(Duration::from_secs(30), "a terminal event", || {
            !events.complete.lock_ignore_poison().is_empty() || !events.errors.lock_ignore_poison().is_empty()
        })
        .await;
        let complete = events.complete.lock_ignore_poison();
        complete
            .first()
            .cloned()
            .unwrap_or_else(|| panic!("the move must complete: {:?}", events.errors.lock_ignore_poison()))
    }
}

/// (appeared, changed, not held)
fn stayed(done: &WriteCompleteEvent) -> (u32, u32, u32) {
    done.appeared_during_move.as_ref().map_or((0, 0, 0), |left| {
        (left.item_count, left.changed_count, left.not_held_count)
    })
}

fn on_server(path: &str) -> AppPathBuf {
    AppPathBuf::parse(path, cmdr_fs::app_path::PathFlavor::Posix).expect("a plain path")
}

/// A server that counts how often it's asked about attributes, and can refuse to say.
struct AskedServer {
    inner: Arc<InMemoryVolume>,
    asks: AtomicUsize,
    refuses: Option<&'static str>,
}

crate::forward_volume_methods!(impl Volume for AskedServer, inner => every_other_method {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn list_xattrs_many<'a>(
        &'a self,
        paths: &'a [AppPathBuf],
    ) -> std::pin::Pin<Box<dyn Future<Output = Vec<XattrNames>> + Send + 'a>> {
        Box::pin(async move {
            self.asks.fetch_add(1, Ordering::Relaxed);
            let mut answers = self.inner.list_xattrs_many(paths).await;
            for (path, answer) in paths.iter().zip(&mut answers) {
                if self.refuses.is_some_and(|name| path.wire().ends_with(name)) {
                    *answer = Err(VolumeError::NotSupported);
                }
            }
            answers
        })
    }
});

async fn server(files: &[&str], refuses: Option<&'static str>) -> Arc<AskedServer> {
    let inner = Arc::new(InMemoryVolume::new("Testnas"));
    for file in files {
        for (at, _) in file.match_indices('/').skip(1) {
            let folder = on_server(&file[..at]);
            if !inner.exists(&folder).await {
                inner.create_directory(&folder).await.expect("mkdir");
            }
        }
        inner.create_file(&on_server(file), b"same").await.expect("seed");
    }
    Arc::new(AskedServer {
        inner,
        asks: AtomicUsize::new(0),
        refuses,
    })
}

/// A document gets no `__MACOSX` entries, so nothing holds a server's attributes. What's inside a
/// tagged folder still goes, and so does a file with only a download's marks.
#[tokio::test]
async fn a_servers_item_the_document_cannot_hold_stays_and_so_does_one_that_cannot_say() {
    let rig = Rig::new("report.docx");
    let server = server(
        &[
            "/docs/tagged.txt",
            "/docs/hidden.txt",
            "/docs/silent.txt",
            "/docs/download.txt",
            "/docs/.dot",
            "/docs/sub/plain.txt",
            "/docs/shy/plain.txt",
            "/picked and tagged.txt",
            "/picked and hidden.txt",
            "/picked.txt",
        ],
        Some("/silent.txt"),
    )
    .await;
    for (path, name, value) in [
        ("/docs/tagged.txt", TAGS, b"bplist00 Red".as_slice()),
        ("/docs/download.txt", "com.apple.quarantine", b"0083"),
        (
            "/docs/download.txt",
            "com.apple.metadata:kMDItemWhereFroms",
            b"bplist00",
        ),
        ("/docs/download.txt", "Zone.Identifier", b"[ZoneTransfer]"),
        ("/docs/sub", TAGS, b"bplist00 Blue"),
        ("/picked and tagged.txt", TAGS, b"bplist00 Red"),
    ] {
        let set = server.inner.write_xattr(&on_server(path), name, value).await;
        set.expect("set the attribute");
    }
    // Samba marks every dot file hidden; the name already says it.
    for path in ["/docs/hidden.txt", "/docs/.dot", "/docs/shy", "/picked and hidden.txt"] {
        let path = on_server(path);
        let mut state = server.inner.read_attributes(&path).await.expect("read the attributes");
        state.dos = DosAttributes::HIDDEN;
        server.inner.write_attributes(&path, &state).await.expect("hide it");
    }

    let picked = ["docs", "picked and tagged.txt", "picked and hidden.txt", "picked.txt"];
    let done = rig.move_in(Arc::clone(&server) as Arc<dyn Volume>, &picked).await;

    for kept in [
        "/docs/tagged.txt",
        "/docs/hidden.txt",
        "/docs/silent.txt",
        "/docs/sub",
        "/docs/shy",
        "/picked and tagged.txt",
        "/picked and hidden.txt",
    ] {
        assert!(server.inner.exists(&on_server(kept)).await, "must stay: {kept}");
    }
    for gone in [
        "/docs/download.txt",
        "/docs/.dot",
        "/docs/sub/plain.txt",
        "/docs/shy/plain.txt",
        "/picked.txt",
    ] {
        assert!(!server.inner.exists(&on_server(gone)).await, "must go: {gone}");
    }
    assert_eq!(stayed(&done), (0, 0, 7));
    assert_eq!(done.appeared_during_move.expect("news").folder_name, "docs");
    // The contents went in either way.
    assert_eq!(
        read_entry(&rig.archive, "docs/tagged.txt").as_deref(),
        Some(b"same".as_slice())
    );
}

/// Explorer hides its thumbnail caches and marks them. Nobody would miss either, so a folder of
/// photos doesn't stay behind for one (`cmdr_fs::os_junk_files`).
#[tokio::test]
async fn a_thumbnail_cache_never_keeps_its_folder() {
    let rig = Rig::new("out.zip");
    let server = server(&["/photos/beach.jpg", "/photos/Thumbs.db"], None).await;
    let cache = on_server("/photos/Thumbs.db");
    let set = server.inner.write_xattr(&cache, "encryptable", b"").await;
    set.expect("set the attribute");
    let mut state = server.inner.read_attributes(&cache).await.expect("read the attributes");
    state.dos = DosAttributes::HIDDEN | DosAttributes::SYSTEM;
    server.inner.write_attributes(&cache, &state).await.expect("hide it");

    let done = rig.move_in(Arc::clone(&server) as Arc<dyn Volume>, &["photos"]).await;

    assert!(!server.inner.exists(&on_server("/photos")).await);
    assert_eq!(stayed(&done), (0, 0, 0));
}

/// 300 files are a few asks, whether they sit in a folder or were picked one by one.
#[tokio::test]
async fn a_server_is_asked_about_many_files_at_once() {
    for picked_one_by_one in [false, true] {
        let rig = Rig::new("out.zip");
        let paths: Vec<String> = (0..300).map(|n| format!("/docs/{n}.txt")).collect();
        let files: Vec<&str> = paths.iter().map(String::as_str).collect();
        let server = server(&files, None).await;
        let picked: Vec<&str> = if picked_one_by_one {
            files.iter().map(|path| path.trim_start_matches('/')).collect()
        } else {
            vec!["docs"]
        };

        let done = rig.move_in(Arc::clone(&server) as Arc<dyn Volume>, &picked).await;

        assert_eq!(stayed(&done), (0, 0, 0));
        assert!(
            !server.inner.exists(&on_server("/docs/299.txt")).await,
            "all of them go"
        );
        // An answer is used for ten times as long as its ask took, so a busy machine may ask again.
        let asks = server.asks.load(Ordering::Relaxed);
        assert!(asks < 30, "asks: {asks}, picked one by one: {picked_one_by_one}");
    }
}

/// A disk where something happens once the zip is written, right before the originals go: when a
/// folder that was stamped is listed the second time.
#[cfg(unix)] // Its cells set extended attributes.
struct EditBeforeTheSweep {
    inner: Arc<dyn Volume>,
    listings: AtomicUsize,
    edit: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

#[cfg(unix)] // See the struct.
impl EditBeforeTheSweep {
    fn of(inner: Arc<dyn Volume>, edit: impl FnOnce() + Send + 'static) -> Arc<dyn Volume> {
        Arc::new(Self {
            inner,
            listings: AtomicUsize::new(0),
            edit: Mutex::new(Some(Box::new(edit))),
        })
    }
}

#[cfg(unix)] // See the struct.
crate::forward_volume_methods!(impl Volume for EditBeforeTheSweep, inner => every_other_method {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn list_directory_as_source<'a>(
        &'a self,
        path: &'a cmdr_fs::app_path::AppPath,
    ) -> std::pin::Pin<Box<dyn Future<Output = Result<Vec<cmdr_fs::entry::FileEntry>, VolumeError>> + Send + 'a>> {
        if self.listings.fetch_add(1, Ordering::Relaxed) == 1
            && let Some(edit) = self.edit.lock_ignore_poison().take()
        {
            edit();
        }
        self.inner.list_directory_as_source(path)
    }
});

/// An attribute moves neither the size nor the date, so only asking again right before the delete
/// shows it.
#[cfg(unix)] // Windows has no extended attributes here.
#[tokio::test]
async fn an_item_tagged_while_the_move_runs_stays() {
    // One a Mac's zip could hold, had it been there in time.
    let name = if cfg!(target_os = "macos") {
        TAGS
    } else {
        "user.xdg.tags"
    };
    let rig = Rig::new("out.zip");
    let (tagged, plain) = (
        rig.write("docs/tagged.txt", b"same"),
        rig.write("docs/plain.txt", b"same"),
    );
    let target = tagged.clone();
    let volume = EditBeforeTheSweep::of(rig.local(), move || {
        xattr::set(&target, name, b"red").expect("tag it");
    });

    let done = rig.move_in(volume, &["docs"]).await;

    assert!(tagged.exists() && !plain.exists());
    assert_eq!(stayed(&done), (0, 0, 1));
}

/// On a local disk each file is asked about right before it goes, ❌ never a folder at a time: what
/// somebody tags once the first one is gone still stays, and so does the folder they tag.
#[cfg(unix)] // Windows has no extended attributes here.
#[tokio::test]
async fn an_item_tagged_between_two_deletes_stays() {
    use crate::transfer::volume::watched_source::{Moment, WatchedSource};

    let rig = Rig::new("out.zip");
    let files = ["docs/1.txt", "docs/2.txt", "docs/3.txt"].map(|name| rig.write(name, b"same"));
    let tagged_late = rig.write("photos/beach.jpg", b"same");
    let volume = WatchedSource::batching(rig.local(), None);
    let (targets, photos) = (files.clone(), rig.src("photos"));
    volume.watch(move |moment| {
        if moment == (Moment::Removed { nth: 1 }) {
            for path in targets.iter().filter(|path| path.exists()).chain([&photos]) {
                xattr::set(path, "user.xdg.tags", b"red").expect("tag it");
            }
        }
    });

    let done = rig.move_in(volume, &["docs", "photos"]).await;

    assert_eq!(
        files.iter().filter(|path| path.exists()).count(),
        2,
        "the first one went"
    );
    assert!(!tagged_late.exists() && rig.src("photos").exists());
    assert_eq!(stayed(&done), (0, 0, 3));
}

/// Linux's own attributes mean nothing in a zip, so nothing there holds them.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_file_with_an_attribute_of_its_own_stays_on_linux() {
    let rig = Rig::new("out.zip");
    let tagged = rig.write("docs/tagged.txt", b"same");
    xattr::set(&tagged, "user.xdg.tags", b"red").expect("set the attribute");
    let picked = rig.write("picked.txt", b"same");
    xattr::set(&picked, "user.xdg.tags", b"red").expect("set the attribute");
    let download = rig.write("docs/download.txt", b"same");
    xattr::set(&download, "user.xdg.origin.url", b"https://example.com").expect("set the attribute");
    let synced = rig.write("docs/synced.txt", b"same");
    for name in ["user.com.dropbox.attributes", "user.com.dropbox.internal"] {
        xattr::set(&synced, name, b"1").expect("set the attribute");
    }
    // The zip has a `kept` already, so the two merge.
    rig.write("kept/plain.txt", b"same");
    xattr::set(rig.src("kept"), "user.xdg.tags", b"blue").expect("set the attribute");

    let done = rig.move_in(rig.local(), &["docs", "picked.txt", "kept"]).await;

    assert!(tagged.exists() && picked.exists() && rig.src("kept").exists());
    assert!(!download.exists() && !rig.src("kept/plain.txt").exists());
    assert_eq!(stayed(&done), (0, 0, 3));
}

/// No archive holds an alternate data stream. The download mark is one too, and never counts.
#[cfg(target_os = "windows")] // NTFS' alternate data streams; no other OS has them.
#[tokio::test]
async fn an_item_with_an_extra_data_stream_stays_on_windows() {
    let write_stream = |item: &Path, name: &str| {
        let mut stream = item.as_os_str().to_owned();
        stream.push(":");
        stream.push(name);
        std::fs::write(stream, "another app's data").expect("a named stream");
    };
    let rig = Rig::new("out.zip");
    for name in [
        "docs/tagged.txt",
        "docs/web.txt",
        "docs/plain.txt",
        "docs/sub/plain.txt",
        "docs/Thumbs.db",
        "picked.txt",
    ] {
        rig.write(name, b"same");
    }
    for name in ["docs/tagged.txt", "docs/sub", "picked.txt"] {
        write_stream(&rig.src(name), "extra");
    }
    for mark in ["Zone.Identifier", "SmartScreen"] {
        write_stream(&rig.src("docs/web.txt"), mark);
    }
    write_stream(&rig.src("docs/Thumbs.db"), "encryptable");

    let done = rig.move_in(rig.local(), &["docs", "picked.txt"]).await;

    for kept in ["docs/tagged.txt", "docs/sub", "picked.txt"] {
        assert!(rig.src(kept).exists(), "must stay: {kept}");
    }
    for gone in ["docs/web.txt", "docs/plain.txt", "docs/sub/plain.txt", "docs/Thumbs.db"] {
        assert!(!rig.src(gone).exists(), "must go: {gone}");
    }
    assert_eq!(stayed(&done), (0, 0, 3));
}

#[cfg(target_os = "macos")]
mod on_this_mac {
    use super::*;

    const FINDER_INFO: &str = "com.apple.FinderInfo";
    const FORK: &str = "com.apple.ResourceFork";

    fn set(path: &Path, name: &str, value: &[u8]) {
        xattr::set(path, name, value).expect("set the attribute");
    }

    /// The Finder flags of a folder with a custom icon.
    fn custom_icon() -> [u8; 32] {
        let mut info = [0; 32];
        info[8] = 0x04;
        info
    }

    fn chflags(flag: &str, path: &Path) {
        let done = std::process::Command::new("/usr/bin/chflags")
            .arg(flag)
            .arg(path)
            .status()
            .expect("run chflags");
        assert!(done.success());
    }

    /// The `__MACOSX` entries hold all of it, so nothing has to stay.
    #[tokio::test]
    async fn what_an_ordinary_zip_holds_goes_from_a_local_disk() {
        let rig = Rig::new("out.zip");
        set(&rig.write("docs/tagged.txt", b"same"), TAGS, b"bplist00 Red\n6");
        // An old Mac font: everything it is sits in the fork, longer than one 4 KiB read.
        set(&rig.write("docs/Font", b""), FORK, &vec![7; 100_000]);
        rig.write("docs/sub/plain.txt", b"same");
        set(&rig.src("docs/sub"), TAGS, b"bplist00 Blue\n4");
        set(&rig.src("docs"), FINDER_INFO, &custom_icon());
        set(&rig.write("picked.txt", b"same"), TAGS, b"bplist00 Red\n6");

        let done = rig.move_in(rig.local(), &["docs", "picked.txt"]).await;

        assert!(!rig.src("docs").exists() && !rig.src("picked.txt").exists());
        assert_eq!(stayed(&done), (0, 0, 0));
    }

    /// A server's attributes come along with the pulled copy, and from there into the zip.
    #[tokio::test]
    async fn what_an_ordinary_zip_holds_goes_from_a_server() {
        let rig = Rig::new("out.zip");
        let server = server(&["/docs/tagged.txt", "/docs/sub/plain.txt", "/picked.txt"], None).await;
        for path in ["/docs/tagged.txt", "/docs/sub", "/picked.txt"] {
            let set = server
                .inner
                .write_xattr(&on_server(path), TAGS, b"bplist00 Red\n6")
                .await;
            set.expect("set the attribute");
        }

        let done = rig
            .move_in(Arc::clone(&server) as Arc<dyn Volume>, &["docs", "picked.txt"])
            .await;

        for gone in ["/docs", "/picked.txt"] {
            assert!(!server.inner.exists(&on_server(gone)).await, "must go: {gone}");
        }
        assert_eq!(stayed(&done), (0, 0, 0));
    }

    /// A document gets no sidecar, so whatever counts would stay.
    #[tokio::test]
    async fn what_a_sync_app_notes_keeps_nothing_and_a_persons_own_mark_does() {
        let rig = Rig::new("report.docx");
        for (rel, name) in [
            ("docs/dropbox.txt", "com.dropbox.attrs"),
            ("docs/drive.txt", "com.google.drivefs.item-id#S"),
            ("docs/ignored.txt", "com.dropbox.ignored"),
        ] {
            let path = rig.write(rel, b"same");
            set(&path, name, b"1");
            set(&path, "com.dropbox.internal", b"1");
        }
        rig.write("synced/plain.txt", b"same");
        set(&rig.src("synced"), "com.dropbox.attrs", b"1");
        set(&rig.src("synced"), "com.apple.fileprovider.dir#N", b"1");

        let done = rig.move_in(rig.local(), &["docs", "synced"]).await;

        assert!(!rig.src("docs/dropbox.txt").exists() && !rig.src("docs/drive.txt").exists());
        assert!(!rig.src("synced").exists(), "a synced folder goes whole");
        assert!(
            rig.src("docs/ignored.txt").exists(),
            "somebody told Dropbox to ignore it"
        );
        assert_eq!(stayed(&done), (0, 0, 1));
    }

    #[tokio::test]
    async fn a_document_leaves_tagged_items_and_a_download_goes() {
        let rig = Rig::new("report.docx");
        let tagged = rig.write("docs/tagged.txt", b"same");
        set(&tagged, TAGS, b"bplist00 Red\n6");
        let font = rig.write("docs/Font", b"");
        set(&font, FORK, b"font");
        let download = rig.write("docs/download.txt", b"same");
        set(&download, "com.apple.quarantine", b"0083;0;Safari;");
        set(&download, "com.apple.metadata:kMDItemWhereFroms", b"bplist00");

        let done = rig.move_in(rig.local(), &["docs"]).await;

        assert!(tagged.exists() && font.exists());
        assert!(!download.exists());
        assert_eq!(stayed(&done), (0, 0, 2));
    }

    /// The zip's own `kept` stays as it is, so the folder's tags and icon are nowhere in it.
    #[tokio::test]
    async fn a_folder_that_merges_keeps_its_own_tags_and_its_files_go() {
        let rig = Rig::new("out.zip");
        set(&rig.write("kept/tagged.txt", b"same"), TAGS, b"bplist00 Red\n6");
        set(&rig.src("kept"), TAGS, b"bplist00 Blue\n4");

        let done = rig.move_in(rig.local(), &["kept"]).await;

        assert!(rig.src("kept").exists());
        assert!(!rig.src("kept/tagged.txt").exists());
        assert_eq!(stayed(&done), (0, 0, 1));
    }

    #[tokio::test]
    async fn a_fork_past_the_archives_limit_stays() {
        let rig = Rig::new("out.zip");
        let big = rig.write("big", b"same");
        set(&big, FORK, &vec![7; 17 * 1024 * 1024]);

        let done = rig.move_in(rig.local(), &["big"]).await;

        assert!(big.exists());
        assert_eq!(stayed(&done), (0, 0, 1));
    }

    #[tokio::test]
    async fn a_hidden_file_stays_and_a_dot_file_goes() {
        let rig = Rig::new("out.zip");
        let hidden = rig.write("docs/hidden.txt", b"same");
        let dot = rig.write("docs/.dot", b"same");
        chflags("hidden", &hidden);
        chflags("hidden", &dot);

        let done = rig.move_in(rig.local(), &["docs"]).await;

        assert!(hidden.exists() && !dot.exists());
        assert_eq!(stayed(&done), (0, 0, 1));
    }

    /// The zip has the first tags, and the second ones are the person's latest word.
    #[tokio::test]
    async fn an_item_retagged_while_the_move_runs_stays() {
        let rig = Rig::new("out.zip");
        let retagged = rig.write("docs/retagged.txt", b"same");
        let tagged = rig.write("docs/tagged.txt", b"same");
        for path in [&retagged, &tagged] {
            set(path, TAGS, b"bplist00 Red\n6");
        }
        let target = retagged.clone();
        let volume = EditBeforeTheSweep::of(rig.local(), move || set(&target, TAGS, b"bplist00 Blue\n4"));

        let done = rig.move_in(volume, &["docs"]).await;

        assert!(retagged.exists() && !tagged.exists());
        assert_eq!(stayed(&done), (0, 0, 1));
    }
}
