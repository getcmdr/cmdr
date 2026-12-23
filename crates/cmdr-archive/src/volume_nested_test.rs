//! An archive inside an archive, read through a local copy
//! (`volume_local_copy.rs`): an `ArchiveVolume` whose parent is another
//! `ArchiveVolume`, with the host's scratch space a test folder.

use std::io::Write;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::testing::AppTestDir;
use cmdr_fs::volume::host::VolumeHost;
use cmdr_fs::volume::host::scratch::TempScratch;
use cmdr_fs::volume::{InMemoryVolume, ListingPhase, ListingProgress, Volume, VolumeError, VolumeReadStream};

use super::ArchiveVolume;
use crate::ArchiveFormat;
use crate::test_fixtures::{
    COMPRESSED_TAR_TOP, build_aes_zip, build_solid_7z, build_zip, compressed_tar_fixture, deflated, encrypted_entry,
    incompressible, stored,
};
use crate::testing::at;

/// What the innermost archive holds.
const LOG: &[u8] = b"test log line 1\ntest log line 2\n";

/// A zip holding `logs/a.log`.
fn inner_zip() -> Vec<u8> {
    build_zip(&[deflated("logs/a.log", LOG), stored("readme.txt", b"inner readme")])
}

/// An outer archive written to a test folder, plus the scratch space nested
/// archives under it unpack into.
struct Nest {
    /// Held for its `Drop`: the outer archive lives here.
    dir: AppTestDir,
    /// Held for its `Drop`: the scratch folders live here.
    scratch_dir: AppTestDir,
    scratch: Arc<TempScratch>,
    host: VolumeHost,
}

impl Nest {
    fn new(budget: u64) -> Self {
        let dir = AppTestDir::new("nested-outer");
        let scratch_dir = AppTestDir::new("nested-scratch");
        let scratch = Arc::new(TempScratch::new(scratch_dir.native().to_path_buf(), budget));
        let host = VolumeHost::builder().scratch(Arc::clone(&scratch) as _).build();
        Self {
            dir,
            scratch_dir,
            scratch,
            host,
        }
    }

    /// The outer archive `name`, holding `bytes`, as a volume on a local parent.
    fn outer(&self, name: &str, bytes: &[u8]) -> Arc<ArchiveVolume> {
        std::fs::write(self.dir.native().join(name), bytes).expect("write the outer fixture");
        let parent = Arc::new(InMemoryVolume::new("parent").with_local_fs_access());
        let format = cmdr_fs::archive_format::format_for_name(name).expect("an archive name");
        Arc::new(ArchiveVolume::new_at(
            parent,
            at(self.dir.app_path(), name),
            format,
            self.host.clone(),
        ))
    }

    /// The archive at `inner` inside `outer`, as its own volume.
    fn inner(&self, outer: &Arc<ArchiveVolume>, inner: &str) -> ArchiveVolume {
        nested(outer, inner, self.host.clone())
    }
}

/// The archive at `inner` inside `outer`, on `host`.
fn nested(outer: &Arc<ArchiveVolume>, inner: &str, host: VolumeHost) -> ArchiveVolume {
    let format =
        cmdr_fs::archive_format::format_for_name(inner.rsplit('/').next().unwrap_or(inner)).expect("an archive name");
    let path: AppPathBuf = at(outer.root(), inner);
    ArchiveVolume::new_at(Arc::clone(outer) as Arc<dyn Volume>, path, format, host)
}

fn names(entries: &[cmdr_fs::entry::FileEntry]) -> Vec<String> {
    let mut names: Vec<String> = entries.iter().map(|e| e.name.wire().into_owned()).collect();
    names.sort();
    names
}

async fn read_all(volume: &ArchiveVolume, inner: &str) -> Result<Vec<u8>, VolumeError> {
    let mut stream = volume.open_read_stream(&at(volume.root(), inner)).await?;
    let mut out = Vec::new();
    while let Some(chunk) = stream.next_chunk().await {
        out.extend_from_slice(&chunk?);
    }
    Ok(out)
}

fn gzip(bytes: &[u8]) -> Vec<u8> {
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(bytes).expect("gzip in memory");
    encoder.finish().expect("finish gzip")
}

/// A gzip tar holding `files`.
fn tar_gz(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut builder = tar::Builder::new(Vec::new());
    for (name, bytes) in files {
        let mut header = tar::Header::new_ustar();
        header.set_size(bytes.len() as u64);
        header.set_mode(0o644);
        header.set_cksum();
        builder
            .append_data(&mut header, name, *bytes)
            .expect("append a tar member");
    }
    gzip(&builder.into_inner().expect("finish the tar"))
}

#[tokio::test]
async fn a_zip_inside_a_zip_lists_and_reads() {
    let nest = Nest::new(1 << 20);
    let outer = nest.outer("outer.zip", &build_zip(&[stored("backups/inner.zip", inner_zip())]));
    let inner = nest.inner(&outer, "backups/inner.zip");

    let root = inner
        .list_directory(inner.root(), None)
        .await
        .expect("the inner archive lists");
    assert_eq!(names(&root), ["logs", "readme.txt"]);
    let logs = inner
        .list_directory(&at(inner.root(), "logs"), None)
        .await
        .expect("a folder in the inner archive lists");
    assert_eq!(names(&logs), ["a.log"]);
    assert_eq!(read_all(&inner, "logs/a.log").await.expect("reads"), LOG);
    // One unpack serves the listing and the read.
    assert_eq!(nest.scratch.reservations(), 1);
}

#[tokio::test]
async fn a_gzip_tar_inside_a_zip_lists_and_reads() {
    let nest = Nest::new(1 << 20);
    let outer = nest.outer(
        "outer.zip",
        &build_zip(&[deflated("sample.taz", compressed_tar_fixture("sample.taz"))]),
    );
    let inner = nest.inner(&outer, "sample.taz");

    let root = inner.list_directory(inner.root(), None).await.expect("lists");
    assert_eq!(names(&root), ["docs", "top.txt"]);
    assert_eq!(read_all(&inner, "top.txt").await.expect("reads"), COMPRESSED_TAR_TOP);
}

#[tokio::test]
async fn a_7z_inside_a_zip_lists_and_reads() {
    let nest = Nest::new(1 << 20);
    let sevenz = build_solid_7z(&[("logs/a.log", LOG)]);
    let outer = nest.outer("outer.zip", &build_zip(&[stored("inner.7z", sevenz)]));
    let inner = nest.inner(&outer, "inner.7z");

    assert_eq!(read_all(&inner, "logs/a.log").await.expect("reads"), LOG);
}

#[tokio::test]
async fn a_zip_inside_a_gzip_tar_lists_and_reads() {
    let nest = Nest::new(1 << 20);
    let zip = inner_zip();
    let outer = nest.outer("outer.tar.gz", &tar_gz(&[("inner.zip", &zip)]));
    let inner = nest.inner(&outer, "inner.zip");

    assert_eq!(read_all(&inner, "logs/a.log").await.expect("reads"), LOG);
}

#[tokio::test]
async fn three_levels_each_unpack_once() {
    let nest = Nest::new(1 << 20);
    let middle = build_zip(&[stored("inner.zip", inner_zip())]);
    let outer = nest.outer("outer.zip", &build_zip(&[stored("middle.zip", middle)]));
    let middle = Arc::new(nest.inner(&outer, "middle.zip"));
    let inner = nest.inner(&middle, "inner.zip");

    assert_eq!(read_all(&inner, "logs/a.log").await.expect("reads"), LOG);
    assert_eq!(nest.scratch.reservations(), 2, "one copy per level below the outermost");
}

#[tokio::test]
async fn a_listing_reports_the_unpack_as_a_phase() {
    let nest = Nest::new(1 << 20);
    let zip = inner_zip();
    let size = zip.len() as u64;
    let outer = nest.outer("outer.zip", &build_zip(&[stored("inner.zip", zip)]));
    let inner = nest.inner(&outer, "inner.zip");

    let ticks: Mutex<Vec<ListingProgress>> = Mutex::new(Vec::new());
    let record = |tick: ListingProgress| ticks.lock().expect("no poison in a test").push(tick);
    inner.list_directory(inner.root(), Some(&record)).await.expect("lists");

    let phases: Vec<ListingPhase> = ticks
        .lock()
        .expect("no poison in a test")
        .iter()
        .filter_map(|tick| tick.phase)
        .collect();
    assert_eq!(
        phases.first(),
        Some(&ListingPhase::UnpackingArchive {
            done_bytes: 0,
            total_bytes: Some(size)
        })
    );
    assert_eq!(
        phases.last(),
        Some(&ListingPhase::UnpackingArchive {
            done_bytes: size,
            total_bytes: Some(size)
        })
    );
}

/// A slow volume that serves its files as streams only, as an archive does.
struct StreamsOnly(InMemoryVolume);

type Answer<'a, T> = Pin<Box<dyn Future<Output = Result<T, VolumeError>> + Send + 'a>>;

impl Volume for StreamsOnly {
    fn name(&self) -> &str {
        self.0.name()
    }
    fn root(&self) -> &AppPath {
        self.0.root()
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn supports_local_fs_access(&self) -> bool {
        false
    }
    fn reads_need_a_local_copy(&self) -> bool {
        true
    }
    fn list_directory<'a>(
        &'a self,
        path: &'a AppPath,
        on_progress: Option<&'a (dyn Fn(ListingProgress) + Sync)>,
    ) -> Answer<'a, Vec<cmdr_fs::entry::FileEntry>> {
        self.0.list_directory(path, on_progress)
    }
    fn get_metadata<'a>(&'a self, path: &'a AppPath) -> Answer<'a, cmdr_fs::entry::FileEntry> {
        self.0.get_metadata(path)
    }
    fn exists<'a>(&'a self, path: &'a AppPath) -> Pin<Box<dyn Future<Output = bool> + Send + 'a>> {
        self.0.exists(path)
    }
    fn is_directory<'a>(&'a self, path: &'a AppPath) -> Answer<'a, bool> {
        self.0.is_directory(path)
    }
    fn open_read_stream<'a>(&'a self, path: &'a AppPath) -> Answer<'a, Box<dyn VolumeReadStream>> {
        self.0.open_read_stream(path)
    }
}

/// The stall watch gives a silent listing 8 s, and below 0.5 MB/s a report every 4 MiB came
/// later than that, so an unpack reports by time: a small one that takes a while still moves.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_slow_unpack_reports_however_few_bytes_have_moved() {
    let nest = Nest::new(1 << 22);
    let zip = build_zip(&[stored("big.bin", incompressible(1 << 20))]);
    let size = zip.len() as u64;
    // About half a second for the inner archive.
    let outer = InMemoryVolume::new("outer").with_bandwidth(2 << 20);
    let path = cmdr_fs::app_path!("/inner.zip");
    outer.create_file(path, &zip).await.expect("load the inner archive");
    let inner = ArchiveVolume::new_at(
        Arc::new(StreamsOnly(outer)),
        path.to_owned(),
        ArchiveFormat::Zip,
        nest.host.clone(),
    );

    let ticks: Mutex<Vec<u64>> = Mutex::new(Vec::new());
    let record = |tick: ListingProgress| {
        if let Some(ListingPhase::UnpackingArchive { done_bytes, .. }) = tick.phase {
            ticks.lock().expect("no poison in a test").push(done_bytes);
        }
    };
    inner.list_directory(inner.root(), Some(&record)).await.expect("lists");

    let ticks = ticks.lock().expect("no poison in a test");
    assert!(ticks.iter().any(|done| (1..size).contains(done)), "{ticks:?}");
    assert!(ticks.windows(2).all(|pair| pair[0] < pair[1]), "{ticks:?}");
}

#[tokio::test]
async fn a_host_with_no_scratch_space_answers_nested_archive() {
    let nest = Nest::new(1 << 20);
    let outer = nest.outer("outer.zip", &build_zip(&[stored("inner.zip", inner_zip())]));
    let inner = nested(&outer, "inner.zip", VolumeHost::detached());

    let err = inner
        .list_directory(inner.root(), None)
        .await
        .expect_err("no room to unpack");
    assert!(matches!(err, VolumeError::NestedArchive(_)), "{err:?}");
}

#[tokio::test]
async fn a_declared_size_over_the_budget_is_refused_before_a_byte_is_written() {
    let zip = inner_zip();
    let nest = Nest::new(zip.len() as u64 - 1);
    let outer = nest.outer("outer.zip", &build_zip(&[stored("inner.zip", zip.clone())]));
    let inner = nest.inner(&outer, "inner.zip");

    let err = inner.list_directory(inner.root(), None).await.expect_err("too large");
    assert!(
        matches!(err, VolumeError::NestedArchiveTooLarge { size, cap, .. } if size == zip.len() as u64 && cap == size - 1),
        "{err:?}"
    );
    assert_eq!(nest.scratch.reservations(), 0, "refused before asking for a folder");
}

#[tokio::test]
async fn a_source_with_no_declared_size_stops_at_the_budget() {
    // A single `.gz` records no size, so the copy only learns it's too large
    // while it writes: the cap is the backstop, and the folder goes at once.
    let zip = inner_zip();
    let budget = zip.len() as u64 / 2;
    let nest = Nest::new(budget);
    let outer = nest.outer("inner.zip.gz", &gzip(&zip));
    let inner = nest.inner(&outer, "inner.zip");

    let err = inner.list_directory(inner.root(), None).await.expect_err("too large");
    assert!(
        matches!(err, VolumeError::NestedArchiveTooLarge { size, cap, .. } if size > budget && cap == budget),
        "{err:?}"
    );
    assert_eq!(nest.scratch.reserved_bytes(), 0, "the refused copy gave its room back");
    let leftovers = cmdr_fs::dir_read::read_dir(nest.scratch_root())
        .expect("read scratch")
        .count();
    assert_eq!(leftovers, 0, "the refused copy's folder is gone");
}

#[tokio::test]
async fn the_copy_goes_with_its_volume() {
    let nest = Nest::new(1 << 20);
    let outer = nest.outer("outer.zip", &build_zip(&[stored("inner.zip", inner_zip())]));
    let inner = nest.inner(&outer, "inner.zip");
    inner.list_directory(inner.root(), None).await.expect("lists");
    assert!(nest.scratch.reserved_bytes() > 0);

    drop(inner);

    assert_eq!(nest.scratch.reserved_bytes(), 0);
    let leftovers = cmdr_fs::dir_read::read_dir(nest.scratch_root())
        .expect("read scratch")
        .count();
    assert_eq!(leftovers, 0, "the copy's folder went with the volume");
}

#[tokio::test]
async fn an_encrypted_outer_entry_asks_for_the_outer_password() {
    let nest = Nest::new(1 << 20);
    let outer_bytes = build_aes_zip(
        &[encrypted_entry("inner.zip", inner_zip())],
        "test-pass-1",
        zip::AesMode::Aes256,
    );
    let outer = nest.outer("outer.zip", &outer_bytes);
    let inner = nest.inner(&outer, "inner.zip");

    let err = inner.list_directory(inner.root(), None).await.expect_err("locked");
    assert!(matches!(err, VolumeError::NeedsPassword { .. }), "{err:?}");

    outer.set_password("test-pass-1".to_string());
    assert_eq!(read_all(&inner, "logs/a.log").await.expect("reads once unlocked"), LOG);
}

#[tokio::test]
async fn an_edited_outer_archive_unpacks_again() {
    let nest = Nest::new(1 << 20);
    let outer = nest.outer("outer.zip", &build_zip(&[stored("inner.zip", inner_zip())]));
    let inner = nest.inner(&outer, "inner.zip");
    assert_eq!(read_all(&inner, "logs/a.log").await.expect("reads"), LOG);

    let edited = build_zip(&[deflated("logs/a.log", b"test log, edited and longer\n")]);
    std::fs::write(
        nest.dir.native().join("outer.zip"),
        build_zip(&[stored("inner.zip", edited)]),
    )
    .expect("rewrite the outer fixture");

    assert_eq!(
        read_all(&inner, "logs/a.log").await.expect("reads"),
        b"test log, edited and longer\n"
    );
    assert_eq!(nest.scratch.reservations(), 2);
}

impl Nest {
    /// Where the scratch folders go.
    fn scratch_root(&self) -> &std::path::Path {
        self.scratch_dir.native()
    }
}

#[tokio::test]
async fn a_password_for_a_locked_outer_entry_goes_to_the_outer_archive() {
    // The inner archive was never unpacked, so the refusal was the outer one's:
    // unlocking the inner volume (the one a pane inside it resolves) hands it on.
    use cmdr_fs::volume::PasswordLocked;
    let nest = Nest::new(1 << 20);
    let outer_bytes = build_aes_zip(
        &[encrypted_entry("inner.zip", inner_zip())],
        "test-pass-1",
        zip::AesMode::Aes256,
    );
    let outer = nest.outer("outer.zip", &outer_bytes);
    let inner = nest.inner(&outer, "inner.zip");
    inner.list_directory(inner.root(), None).await.expect_err("locked");

    inner.unlock("test-pass-1".to_string()).await.expect("stored");

    assert_eq!(read_all(&inner, "logs/a.log").await.expect("reads once unlocked"), LOG);
}

#[tokio::test]
async fn a_password_for_a_locked_inner_archive_stays_with_it() {
    use cmdr_fs::volume::PasswordLocked;
    let nest = Nest::new(1 << 20);
    let inner_bytes = build_aes_zip(
        &[encrypted_entry("secret.txt", LOG.to_vec())],
        "test-pass-2",
        zip::AesMode::Aes256,
    );
    let outer = nest.outer("outer.zip", &build_zip(&[stored("inner.zip", inner_bytes)]));
    let inner = nest.inner(&outer, "inner.zip");
    let err = read_all(&inner, "secret.txt").await.expect_err("locked");
    assert!(matches!(err, VolumeError::NeedsPassword { .. }), "{err:?}");

    inner.unlock("test-pass-2".to_string()).await.expect("stored");

    assert_eq!(read_all(&inner, "secret.txt").await.expect("reads once unlocked"), LOG);
    assert!(outer.password_snapshot().is_none(), "the outer archive got nothing");
}
