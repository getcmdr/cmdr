//! What each walker does with a listing row's own path (`FileEntry.path`), read through
//! `listed_name.rs::listed_path`: a `..` row is no row (the row door refuses it), and a name
//! holding `\` (APFS's, SFTP's, or MTP's one-name `foo\..`) is a plain name on every
//! host's POSIX volume. An absolute row outside the listed folder still passes as it
//! always did (#1444).

use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::copy::copy_volumes_with_progress;
use super::r#move::move_volumes_with_progress;
use super::rename_merge_test_support::make_state;
use crate::event_sinks::CollectorEventSink;
use crate::testing::TestOperations;
use crate::types::VolumeCopyConfig;
use cmdr_fs::app_path;
use cmdr_fs::app_path::AppPath;
use cmdr_fs::entry::{FileEntry, NotARow};
use cmdr_fs::volume::{BackendKind, InMemoryVolume, ListingProgress, Volume, VolumeError};

/// A climbing row and an out-of-folder one, for the child really at `/album/evil.txt`.
const CLIMBING: &str = "/album/../victim.txt";

/// An in-memory volume whose listing of `folder` reports `reported` as the path of the row
/// really at `real`, from its `lie_from`-th listing of that folder on (0: every listing).
/// Its listings never mark a link, as Samba's don't, so `hidden_links` asks about folders.
struct LyingRows {
    inner: InMemoryVolume,
    folder: &'static str,
    real: &'static str,
    reported: &'static str,
    lie_from: usize,
    listings: AtomicUsize,
}

impl LyingRows {
    fn new(inner: InMemoryVolume, folder: &'static str, real: &'static str, reported: &'static str) -> Self {
        Self {
            inner,
            folder,
            real,
            reported,
            lie_from: 0,
            listings: AtomicUsize::new(0),
        }
    }
}

impl Volume for LyingRows {
    crate::forward_volume_methods!(inner => name, root, get_metadata, exists, is_directory, create_directory,
        create_file, delete, rename, get_space_info, supports_streaming, scan_for_copy, open_read_stream,
        write_from_stream);
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn backend_kind(&self) -> BackendKind {
        BackendKind::Smb
    }
    fn list_directory<'a>(
        &'a self,
        path: &'a AppPath,
        on_progress: Option<&'a (dyn Fn(ListingProgress) + Sync)>,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<FileEntry>, VolumeError>> + Send + 'a>> {
        Box::pin(async move {
            let mut entries = self.inner.list_directory(path, on_progress).await?;
            if path.as_str() == self.folder && self.listings.fetch_add(1, Ordering::SeqCst) >= self.lie_from {
                for entry in &mut entries {
                    if entry.path == self.real {
                        entry.path = AppPath::from_listed_row(self.reported)
                            .expect("a row path")
                            .into_owned();
                    }
                }
            }
            Ok(entries)
        })
    }
}

fn config() -> VolumeCopyConfig {
    VolumeCopyConfig {
        progress_interval_ms: 0,
        ..VolumeCopyConfig::default()
    }
}

/// `/album/evil.txt`, `/album/keep.txt`, and `/victim.txt` beside the album.
async fn album() -> InMemoryVolume {
    let volume = InMemoryVolume::new("Source").with_space_info(10_000_000, 10_000_000);
    volume.create_directory(app_path!("/album")).await.unwrap();
    volume.create_file(app_path!("/album/evil.txt"), b"EVIL").await.unwrap();
    volume.create_file(app_path!("/album/keep.txt"), b"KEEP").await.unwrap();
    volume.create_file(app_path!("/victim.txt"), b"VICTIM").await.unwrap();
    volume
}

async fn inbox() -> Arc<InMemoryVolume> {
    let dest = Arc::new(InMemoryVolume::new("Dest").with_space_info(10_000_000, 10_000_000));
    dest.create_directory(app_path!("/inbox")).await.unwrap();
    dest
}

async fn read(volume: &dyn Volume, path: &str) -> Option<Vec<u8>> {
    let mut stream = volume
        .open_read_stream(AppPath::from_normalized(path).expect("canonical"))
        .await
        .ok()?;
    let mut out = Vec::new();
    while let Some(chunk) = stream.next_chunk().await {
        out.extend_from_slice(&chunk.ok()?);
    }
    Some(out)
}

/// A climbing row is no row: re-pinned at the row door, which refuses `/album/../victim.txt`
/// (and a climbing folder row) where a backend lists it, so the listing skips and counts it.
/// No walker (the merge, the move's sweep, `remove_tree`, `hidden_links`) ever meets one;
/// `listed_path` reads the typed field.
#[test]
fn a_climbing_row_is_refused_at_the_row_door() {
    for climbing in [CLIMBING, "/album/../elsewhere"] {
        let refused = FileEntry::from_listed_text("evil.txt", climbing, false, false);
        assert!(matches!(refused, Err(NotARow::Path(_))), "{climbing}: {refused:?}");
    }
}

/// An absolute row outside the listed folder still passes, as it always did: the merge
/// reads the row's own path. The gap a real "under its folder" check closes (#1444).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_merge_reads_an_out_of_folder_row_as_listed() {
    let engine = TestOperations::new();
    let source = Arc::new(LyingRows::new(
        album().await,
        "/album",
        "/album/evil.txt",
        "/victim.txt",
    ));
    let dest = inbox().await;
    copy_volumes_with_progress(
        Arc::new(CollectorEventSink::new()),
        "listed-row-merge-outside",
        &make_state(&engine),
        Arc::clone(&source) as Arc<dyn Volume>,
        &crate::testing::app_paths_of(&[PathBuf::from("/album")]),
        Arc::clone(&dest) as Arc<dyn Volume>,
        &crate::testing::app_path_of(Path::new("/inbox")),
        &config(),
    )
    .await
    .expect("the copy runs");
    assert_eq!(
        read(&*dest, "/inbox/album/evil.txt").await.as_deref(),
        Some(&b"VICTIM"[..]),
        "today's behavior, pinned until #1444"
    );
    assert_eq!(read(&*source, "/victim.txt").await.as_deref(), Some(&b"VICTIM"[..]));
}

/// A name holding `\` is one name on a POSIX volume: a folder holding `foo\..` and
/// `..\bar` copies and moves whole, and the move's sweep takes them along, on every host
/// (`InMemoryVolume` keys its store by app path, so Windows holds `foo\..` as one name too).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_backslash_name_copies_and_moves_as_one_name() {
    let engine = TestOperations::new();
    for moving in [false, true] {
        let source = Arc::new(InMemoryVolume::new("Source").with_space_info(10_000_000, 10_000_000));
        source.create_directory(app_path!("/album")).await.unwrap();
        source.create_file(app_path!("/album/foo\\.."), b"ONE").await.unwrap();
        source.create_file(app_path!("/album/..\\bar"), b"TWO").await.unwrap();
        let dest = inbox().await;
        let (events, state) = (Arc::new(CollectorEventSink::new()), make_state(&engine));
        let (src, dst) = (
            Arc::clone(&source) as Arc<dyn Volume>,
            Arc::clone(&dest) as Arc<dyn Volume>,
        );
        let sources = [PathBuf::from("/album")];
        let result = if moving {
            move_volumes_with_progress(
                events,
                "bs-move",
                &state,
                src,
                &crate::testing::app_paths_of(&sources),
                dst,
                &crate::testing::app_path_of(Path::new("/inbox")),
                &config(),
            )
            .await
        } else {
            copy_volumes_with_progress(
                events,
                "bs-copy",
                &state,
                src,
                &crate::testing::app_paths_of(&sources),
                dst,
                &crate::testing::app_path_of(Path::new("/inbox")),
                &config(),
            )
            .await
        };
        assert!(result.is_ok(), "moving={moving}: {result:?}");
        assert_eq!(read(&*dest, "/inbox/album/foo\\..").await.as_deref(), Some(&b"ONE"[..]));
        assert_eq!(read(&*dest, "/inbox/album/..\\bar").await.as_deref(), Some(&b"TWO"[..]));
        assert_eq!(
            !source.exists(app_path!("/album/foo\\..")).await,
            moving,
            "moving={moving}"
        );
    }
}
