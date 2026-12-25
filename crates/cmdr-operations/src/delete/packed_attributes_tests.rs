//! "Move into the archive" keeps an original whose tags, comment, icon, or resource fork the
//! archive doesn't hold: the delete is permanent, and some old Mac files keep everything they
//! have in the fork.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use cmdr_archive::test_fixtures::apple_double_sidecar;
use cmdr_fs::app_path;
use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::volume::{InMemoryVolume, Volume, VolumeError, XattrNames};

use super::packed_sweep_tests::{ActOn, Cell, LOCAL, REMOTE, an_hour_ago, counts, posix, set_modified};
use crate::testing::app_path_of;

const TAGS: &str = "com.apple.metadata:_kMDItemUserTags";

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

impl AskedServer {
    fn install(cell: &Cell, inner: &Arc<InMemoryVolume>, refuses: Option<&'static str>) -> Arc<Self> {
        let server = Arc::new(Self {
            inner: Arc::clone(inner),
            asks: AtomicUsize::new(0),
            refuses,
        });
        cell.engine
            .volumes()
            .register(REMOTE, Arc::clone(&server) as Arc<dyn Volume>);
        server
    }
}

/// No archive holds a server's attributes. One that can't say what a file wears keeps it.
#[tokio::test]
async fn a_server_item_with_attributes_stays_and_so_does_one_that_cannot_say() {
    let cell = Cell::new();
    let inner = cell
        .server(&[
            ("/docs/tagged.txt", b"same"),
            ("/docs/typed.txt", b"same"),
            ("/docs/plain.txt", b"same"),
            ("/docs/silent.txt", b"same"),
            ("/docs/sub/plain.txt", b"same"),
        ])
        .await;
    let sources = [posix("/docs")];
    for (path, name, value) in [
        (app_path!("/docs/tagged.txt"), TAGS, b"bplist00 Red".as_slice()),
        (app_path!("/docs/typed.txt"), "com.apple.FinderInfo", b"TEXTttxt"),
        // An empty Finder Info and a download's marks say nothing.
        (app_path!("/docs/plain.txt"), "com.apple.FinderInfo", &[0; 32]),
        (app_path!("/docs/plain.txt"), "com.apple.quarantine", b"0083"),
        (app_path!("/docs/plain.txt"), "Zone.Identifier", b"[ZoneTransfer]"),
        (app_path!("/docs/sub"), TAGS, b"bplist00 Blue"),
    ] {
        inner.write_xattr(path, name, value).await.expect("set the attribute");
    }
    AskedServer::install(&cell, &inner, Some("/silent.txt"));
    let packed_by = cell.compress(REMOTE, &sources, &ActOn::quiet()).await;

    let done = cell.delete(REMOTE, &sources, &packed_by).await;

    for kept in ["tagged.txt", "typed.txt", "silent.txt", "sub"] {
        assert!(
            inner.exists(&posix(&format!("/docs/{kept}"))).await,
            "must stay: {kept}"
        );
    }
    for gone in ["plain.txt", "sub/plain.txt"] {
        assert!(!inner.exists(&posix(&format!("/docs/{gone}"))).await, "must go: {gone}");
    }
    let left = done.appeared_during_move.expect("what stayed is news");
    assert_eq!((left.not_held_count, left.folder_name.as_str()), (4, "docs"));
    assert_eq!(counts(Some(left)), (0, 0, 0));
}

/// A share says Hidden and Read-only on the row itself, and no archive has a place for them.
#[tokio::test]
async fn a_hidden_or_read_only_server_item_stays_and_a_dot_file_goes() {
    use cmdr_fs::metadata::DosAttributes;

    let cell = Cell::new();
    let inner = cell
        .server(&[
            ("/docs/hidden.txt", b"same"),
            ("/docs/locked.txt", b"same"),
            ("/docs/archived.txt", b"same"),
            ("/docs/.dot", b"same"),
            ("/docs/sub/a.txt", b"same"),
            ("/docs/customized/a.txt", b"same"),
            ("/picked/a.txt", b"same"),
        ])
        .await;
    for (path, bit) in [
        ("/docs/hidden.txt", DosAttributes::HIDDEN),
        ("/docs/locked.txt", DosAttributes::READ_ONLY),
        // Windows sets this one on every file it writes.
        ("/docs/archived.txt", DosAttributes::ARCHIVE),
        // Samba marks every dot file hidden; the name already says it.
        ("/docs/.dot", DosAttributes::HIDDEN),
        ("/docs/sub", DosAttributes::HIDDEN),
        // On a folder it's Explorer's customization marker, never a lock.
        ("/docs/customized", DosAttributes::READ_ONLY),
        ("/picked", DosAttributes::HIDDEN),
    ] {
        let path = posix(path);
        let mut state = inner.read_attributes(&path).await.expect("read the attributes");
        state.dos = bit;
        inner.write_attributes(&path, &state).await.expect("set the attribute");
    }
    let sources = [posix("/docs"), posix("/picked")];
    let packed_by = cell.compress(REMOTE, &sources, &ActOn::quiet()).await;

    let done = cell.delete(REMOTE, &sources, &packed_by).await;

    for kept in ["/docs/hidden.txt", "/docs/locked.txt", "/docs/sub", "/picked"] {
        assert!(inner.exists(&posix(kept)).await, "must stay: {kept}");
    }
    for gone in [
        "/docs/archived.txt",
        "/docs/.dot",
        "/docs/sub/a.txt",
        "/docs/customized",
        "/picked/a.txt",
    ] {
        assert!(!inner.exists(&posix(gone)).await, "must go: {gone}");
    }
    assert_eq!(
        done.appeared_during_move.expect("what stayed is news").not_held_count,
        4
    );
}

/// 1,000 files are a few asks, whether they sit in a folder or were picked one by one.
#[tokio::test]
async fn a_server_is_asked_about_many_files_at_once() {
    for picked_one_by_one in [false, true] {
        let cell = Cell::new();
        let paths: Vec<String> = (0..1_000).map(|n| format!("/docs/{n}.txt")).collect();
        let files: Vec<(&str, &[u8])> = paths.iter().map(|path| (path.as_str(), b"same".as_slice())).collect();
        let inner = cell.server(&files).await;
        let server = AskedServer::install(&cell, &inner, None);
        let sources: Vec<AppPathBuf> = if picked_one_by_one {
            paths.iter().map(|path| posix(path)).collect()
        } else {
            vec![posix("/docs")]
        };
        let packed_by = cell.compress(REMOTE, &sources, &ActOn::quiet()).await;

        let done = cell.delete(REMOTE, &sources, &packed_by).await;

        assert_eq!(done.files_processed, 1_000);
        // Four for the files, and one for each folder, of which there are two.
        let asks = server.asks.load(Ordering::Relaxed);
        assert!(asks <= 6, "asks: {asks}, picked one by one: {picked_one_by_one}");
    }
}

/// The completion says what the archive is missing, so "Compressed 1 folder" isn't taken for all of it.
#[tokio::test]
async fn a_compress_names_the_links_it_left_out() {
    let cell = Cell::new();
    cell.write("docs/a.txt", b"same");
    cmdr_fs::testing::symlink("a.txt", cell.local("docs/latest")).expect("symlink");
    cmdr_fs::testing::symlink("docs", cell.local("shortcut")).expect("symlink");
    let events = ActOn::quiet();
    let sources = ["docs", "shortcut"].map(|name| app_path_of(&cell.local(name)));

    cell.compress(LOCAL, &sources, &events).await;

    let done = events.completed().await;
    let left_out = done.left_out.expect("a link is left out");
    let names = ["shortcut", "latest"].map(str::to_string).to_vec();
    assert_eq!((left_out.item_count, left_out.names), (2, names));
    assert_eq!(left_out.reason, crate::types::LeftOutReason::Links);
    assert_eq!(done.files_skipped, 2);
    // A pane shows a link to a folder as a folder, so that's the count that drops by one.
    let tops = done.top_level_skipped.expect("one was picked");
    assert_eq!((tops.files, tops.folders), (0, 1));
}

/// A zip's own `__MACOSX` entries go with the entries they belong to, and no compress reads them.
#[tokio::test]
async fn an_entry_of_a_zip_that_wears_attributes_stays_in_it() {
    let cell = Cell::new();
    let zip = cell.local("box.zip");
    let tags = apple_double_sidecar(&[(TAGS, b"bplist00 Red")]);
    let quarantine = apple_double_sidecar(&[("com.apple.quarantine", b"0083")]);
    let mut writer = zip::ZipWriter::new(std::fs::File::create(&zip).expect("create"));
    for (name, bytes) in [
        ("tagged/a.txt", b"aaaa".as_slice()),
        ("__MACOSX/tagged/._a.txt", &tags),
        ("download.txt", b"bbbb"),
        ("__MACOSX/._download.txt", &quarantine),
        ("plain.txt", b"cccc"),
    ] {
        writer
            .start_file(name, zip::write::SimpleFileOptions::default())
            .expect("entry");
        std::io::Write::write_all(&mut writer, bytes).expect("bytes");
    }
    writer.finish().expect("finish");
    set_modified(&zip, an_hour_ago());
    let zip_app = app_path_of(&zip);
    let archive: Arc<dyn Volume> = Arc::new(cmdr_archive::ArchiveVolume::new_at(
        crate::local_disk::folder_volume("disk", "/", crate::host::testing::pane_order_host()),
        zip_app.clone(),
        cmdr_archive::ArchiveFormat::Zip,
        crate::host::testing::pane_order_host(),
    ));
    cell.engine
        .volumes()
        .route(&zip_app, cmdr_fs::volume::RoutedKind::Archive, archive);
    let sources = ["tagged", "download.txt", "plain.txt"].map(|name| app_path_of(&zip.join(name)));
    let packed_by = cell.compress(LOCAL, &sources, &ActOn::quiet()).await;

    let done = cell.delete(LOCAL, &sources, &packed_by).await;

    let left = zip::ZipArchive::new(std::fs::File::open(&zip).expect("open")).expect("zip");
    let mut names: Vec<String> = left
        .file_names()
        .map(|name| name.expect("a decodable name").into_owned())
        .collect();
    names.sort();
    assert_eq!(names, ["__MACOSX/tagged/._a.txt", "tagged/a.txt"]);
    assert_eq!(done.appeared_during_move.expect("news").not_held_count, 1);
}

/// No archive holds an alternate data stream: a tagger's or a sync client's own notes would be gone
/// for good. The download mark is one too, and never counts (#2320).
#[cfg(target_os = "windows")] // NTFS' alternate data streams; no other OS has them.
#[tokio::test]
async fn an_item_with_an_extra_data_stream_stays_beside_a_zip_and_a_7z() {
    use cmdr_fs::os_junk_files::OsJunkFiles;

    for archive in ["out.zip", "out.7z"] {
        let cell = Cell::new();
        for name in [
            "docs/tagged.txt",
            "docs/web.txt",
            "docs/plain.txt",
            "docs/sub/plain.txt",
        ] {
            cell.write(name, b"same");
        }
        for (name, stream) in [
            ("docs/tagged.txt", "extra"),
            ("docs/web.txt", "Zone.Identifier"),
            ("docs/sub", "extra"),
        ] {
            let item = cell.local(name);
            let mut path = item.as_os_str().to_owned();
            path.push(":");
            path.push(stream);
            std::fs::write(path, "another app's data").expect("a named stream");
            // Writing a stream moves the file's date.
            if item.is_file() {
                set_modified(&item, an_hour_ago());
            }
        }
        let sources = [app_path_of(&cell.local("docs"))];
        let packed_by = cell
            .compress_as(archive, OsJunkFiles::Include, LOCAL, &sources, &ActOn::quiet())
            .await;

        let done = cell.delete(LOCAL, &sources, &packed_by).await;

        for kept in ["docs/tagged.txt", "docs/sub"] {
            assert!(cell.local(kept).exists(), "{archive}: must stay: {kept}");
        }
        for gone in ["docs/web.txt", "docs/plain.txt", "docs/sub/plain.txt"] {
            assert!(!cell.local(gone).exists(), "{archive}: must go: {gone}");
        }
        let left = done.appeared_during_move.expect("what stayed is news");
        assert_eq!(left.not_held_count, 2, "{archive}");
        assert_eq!(counts(Some(left)), (0, 0, 0), "{archive}");
    }
}

#[cfg(target_os = "macos")]
mod on_this_mac {
    use std::path::Path;

    use cmdr_fs::os_junk_files::OsJunkFiles;

    use super::*;

    const COMMENT: &str = "com.apple.metadata:kMDItemFinderComment";
    const FINDER_INFO: &str = "com.apple.FinderInfo";
    const QUARANTINE: &str = "com.apple.quarantine";
    const FORK: &str = "com.apple.ResourceFork";

    /// Sets the attribute an hour ago: writing a fork moves the file's date.
    fn set(path: &Path, name: &str, value: &[u8]) {
        xattr::set(path, name, value).expect("set the attribute");
        if path.is_file() {
            set_modified(path, an_hour_ago());
        }
    }

    /// The Finder flags of a folder with a custom icon.
    fn custom_icon() -> [u8; 32] {
        let mut info = [0; 32];
        info[8] = 0x04;
        info
    }

    /// A folder tree with one of everything the archive may not hold, and plain files beside them.
    fn furnished() -> (Cell, Vec<AppPathBuf>) {
        let cell = Cell::new();
        set(&cell.write("docs/tagged.txt", b"same"), TAGS, b"bplist00 Red\n6");
        set(&cell.write("docs/commented.txt", b"same"), COMMENT, b"bplist00 hello");
        // An old Mac font: everything it is sits in the fork, longer than one 4 KiB read.
        set(&cell.write("docs/Font", b""), FORK, &vec![7; 100_000]);
        cell.write("docs/folder/plain.txt", b"same");
        set(&cell.local("docs/folder"), TAGS, b"bplist00 Blue\n4");
        cell.write("docs/icon/plain.txt", b"same");
        set(&cell.local("docs/icon"), FINDER_INFO, &custom_icon());
        // The icon itself: a fork, in a file Finder hides through its Finder Info.
        let icon = cell.write("docs/icon/Icon\r", b"");
        set(&icon, FORK, &[7; 10_000]);
        let mut info = [0; 32];
        info[..8].copy_from_slice(b"iconMACS");
        info[8] = 0x40;
        set(&icon, FINDER_INFO, &info);
        let download = cell.write("docs/plain/download.txt", b"same");
        set(&download, QUARANTINE, b"0083;0;Safari;");
        set(&download, "com.apple.lastuseddate#PS", &[1; 16]);
        set(
            &download,
            "com.apple.metadata:kMDItemWhereFroms",
            b"bplist00 https://example.com",
        );
        set(&cell.local("docs/plain"), QUARANTINE, b"0083;0;Safari;");
        let sources = vec![app_path_of(&cell.local("docs"))];
        (cell, sources)
    }

    #[tokio::test]
    async fn an_archive_without_attributes_leaves_every_item_that_has_some() {
        for (archive, junk) in [
            ("out.7z", OsJunkFiles::Include),
            ("out.7z", OsJunkFiles::Skip),
            ("out.zip", OsJunkFiles::Skip),
        ] {
            let (cell, sources) = furnished();
            let packed_by = cell.compress_as(archive, junk, LOCAL, &sources, &ActOn::quiet()).await;

            cell.delete(LOCAL, &sources, &packed_by).await;

            for kept in ["tagged.txt", "commented.txt", "Font", "folder", "icon/Icon\r"] {
                assert!(
                    cell.local(&format!("docs/{kept}")).exists(),
                    "{archive}: must stay: {kept}"
                );
            }
            for gone in ["plain", "folder/plain.txt", "icon/plain.txt"] {
                assert!(
                    !cell.local(&format!("docs/{gone}")).exists(),
                    "{archive}: must go: {gone}"
                );
            }
        }
    }

    /// The `__MACOSX` entries hold it all, the whole of a long fork included.
    #[tokio::test]
    async fn a_plain_zip_holds_the_attributes_so_everything_goes() {
        let (cell, sources) = furnished();
        let packed_by = cell.compress(LOCAL, &sources, &ActOn::quiet()).await;

        let done = cell.delete(LOCAL, &sources, &packed_by).await;

        assert!(!cell.local("docs").exists());
        assert_eq!(counts(done.appeared_during_move), (0, 0, 0));
        let out = cell.local("extracted");
        let extracted = std::process::Command::new("/usr/bin/ditto")
            .args(["-x", "-k"])
            .arg(cell.local("out.zip"))
            .arg(&out)
            .status()
            .expect("run ditto");
        assert!(extracted.success());
        let fork = std::fs::read(out.join("docs/Font/..namedfork/rsrc")).expect("read the fork");
        assert!(fork == vec![7; 100_000], "a fork of {} bytes came back", fork.len());
    }

    #[tokio::test]
    async fn a_fork_past_the_archives_limit_stays() {
        let cell = Cell::new();
        let big = cell.write("docs/big", b"same");
        set(&big, FORK, &vec![7; 17 * 1024 * 1024]);
        let small = cell.write("docs/small", b"same");
        set(&small, FORK, b"small");
        let sources = [app_path_of(&cell.local("docs"))];
        let packed_by = cell.compress(LOCAL, &sources, &ActOn::quiet()).await;

        cell.delete(LOCAL, &sources, &packed_by).await;

        assert!(big.exists());
        assert!(!small.exists());
    }

    /// Nothing about a folder on APFS shows that its tags changed, so they're compared.
    #[tokio::test]
    async fn a_folder_tagged_while_cmdr_asks_stays() {
        let cell = Cell::new();
        for name in ["first", "retagged", "same"] {
            cell.write(&format!("docs/{name}/a.txt"), b"same");
        }
        set(&cell.local("docs/retagged"), TAGS, b"bplist00 Red\n6");
        set(&cell.local("docs/same"), TAGS, b"bplist00 Red\n6");
        let sources = [app_path_of(&cell.local("docs"))];
        let packed_by = cell.compress(LOCAL, &sources, &ActOn::quiet()).await;
        set(&cell.local("docs/first"), TAGS, b"bplist00 Red\n6");
        set(&cell.local("docs/retagged"), TAGS, b"bplist00 Blue\n4");

        cell.delete(LOCAL, &sources, &packed_by).await;

        assert!(cell.local("docs/first").exists() && cell.local("docs/retagged").exists());
        assert!(!cell.local("docs/same").exists());
    }

    /// Hidden and Locked are flags of the disk, which no archive entry has a place for.
    #[tokio::test]
    async fn a_hidden_or_locked_item_stays_and_a_dot_file_goes() {
        let cell = Cell::new();
        for name in ["docs/hidden.txt", "docs/locked.txt", "docs/.dot", "docs/folder/a.txt"] {
            cell.write(name, b"same");
        }
        let flag = |flag: &str, name: &str| {
            let done = std::process::Command::new("/usr/bin/chflags")
                .arg(flag)
                .arg(cell.local(name))
                .status()
                .expect("run chflags");
            assert!(done.success());
        };
        flag("hidden", "docs/hidden.txt");
        // Samba marks every dot file hidden; the name already says it.
        flag("hidden", "docs/.dot");
        flag("hidden", "docs/folder");
        flag("uchg", "docs/locked.txt");
        let sources = [app_path_of(&cell.local("docs"))];
        let packed_by = cell.compress(LOCAL, &sources, &ActOn::quiet()).await;

        cell.delete(LOCAL, &sources, &packed_by).await;

        flag("nouchg", "docs/locked.txt");
        assert!(cell.local("docs/hidden.txt").exists() && cell.local("docs/locked.txt").exists());
        assert!(cell.local("docs/folder").exists() && !cell.local("docs/folder/a.txt").exists());
        assert!(!cell.local("docs/.dot").exists());
    }
}
