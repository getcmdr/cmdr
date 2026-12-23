//! Tests for the one-pass sequential-archive extraction path in
//! `volume/strategy.rs` (`copy_single_path` → `extract_sequential_subtree`):
//! nested-subtree correctness through the plan + single-decode data pass, the
//! random-vs-sequential routing gate, and cancellation between members.
//!
//! The source is a real `ArchiveVolume` over a `.tar.gz` on disk (a compressed
//! tar is sequential-access, so it takes the one-pass path); the destination is
//! an `InMemoryVolume`, so the write lands through the normal `write_from_stream`.
#![cfg(unix)] // POSIX-only cells: `LocalPosixVolume`, POSIX modes, or errnos (windows-port plan, tasks 35 and 36).

use super::super::faulty_volume::forward_volume_methods;
use super::super::folder_metadata::SourceFolderDates;
use super::super::transfer_error::PathedVolumeError;
use super::test_support::make_state;
use super::*;
use crate::transfer::transfer_driver::LeafProgressLedger;
use cmdr_fs::app_path;
use std::future::Future;
use std::io::Write;
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use cmdr_archive::{ArchiveFormat, ArchiveVolume, TarCodec};
use cmdr_fs::volume::host::VolumeHost;
use cmdr_fs::volume::{
    InMemoryVolume, StreamLength, StreamWriteProgress, StreamWritten, Volume, VolumeError, VolumeReadStream,
};

use crate::state::OperationIntent;
use crate::testing::TestOperations;
use cmdr_fs::testing::TestDir;
use cmdr_fs::volume::WriteMode;

/// A tar entry to build into a fixture.
enum Item<'a> {
    File(&'a str, &'a [u8]),
    /// A file whose tar header records mode `0o755`, the way a release tarball
    /// records a script.
    ExecFile(&'a str, &'a [u8]),
    Dir(&'a str),
    Symlink(&'a str, &'a str),
}

/// Builds a gzip-compressed tar from `(name, bytes)` files and writes it to a
/// unique temp path (the local-backed `ArchiveVolume` reads a real file). Cleaned
/// up by [`TarGzFixture`]'s `Drop`.
fn write_targz(files: &[(&str, &[u8])]) -> (TestDir, PathBuf) {
    let items: Vec<Item> = files.iter().map(|(n, d)| Item::File(n, d)).collect();
    write_targz_items(&items)
}

/// Like [`write_targz`] but accepts dirs and symlinks too.
fn write_targz_items(items: &[Item]) -> (TestDir, PathBuf) {
    let mut builder = ::tar::Builder::new(Vec::new());
    for item in items {
        let mut header = ::tar::Header::new_ustar();
        header.set_mtime(1_700_000_000);
        header.set_mode(0o644);
        match item {
            Item::File(name, data) => {
                header.set_size(data.len() as u64);
                header.set_entry_type(::tar::EntryType::Regular);
                header.set_cksum();
                builder.append_data(&mut header, name, *data).expect("append file");
            }
            Item::ExecFile(name, data) => {
                header.set_size(data.len() as u64);
                header.set_mode(0o755);
                header.set_entry_type(::tar::EntryType::Regular);
                header.set_cksum();
                builder.append_data(&mut header, name, *data).expect("append exec file");
            }
            Item::Dir(name) => {
                header.set_size(0);
                header.set_mode(0o755);
                header.set_entry_type(::tar::EntryType::Directory);
                header.set_cksum();
                builder
                    .append_data(&mut header, name, std::io::empty())
                    .expect("append dir");
            }
            Item::Symlink(name, target) => {
                header.set_size(0);
                header.set_entry_type(::tar::EntryType::Symlink);
                header.set_link_name(target).expect("set link");
                header.set_cksum();
                builder
                    .append_data(&mut header, name, std::io::empty())
                    .expect("append symlink");
            }
        }
    }
    let plain = builder.into_inner().expect("finish tar");
    let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    enc.write_all(&plain).expect("gz write");
    let bytes = enc.finish().expect("gz finish");

    let dir = TestDir::new("seq-extract");
    let path = dir.join("fixture.tar.gz");
    std::fs::write(&path, bytes).expect("write fixture");
    (dir, path)
}

/// Owns a scratch `.tar.gz` and hands out an `ArchiveVolume` over it; the
/// directory goes away on drop.
struct TarGzFixture {
    /// Held for its `Drop`: it owns the directory `path` lives in.
    _dir: TestDir,
    path: PathBuf,
}

impl TarGzFixture {
    fn new(files: &[(&str, &[u8])]) -> Self {
        let (dir, path) = write_targz(files);
        Self { _dir: dir, path }
    }

    fn from_items(items: &[Item]) -> Self {
        let (dir, path) = write_targz_items(items);
        Self { _dir: dir, path }
    }

    fn volume(&self) -> Arc<dyn Volume> {
        // A local-backed parent, so the archive reads its real temp file via the
        // `LocalFileSource` fast path.
        let parent: Arc<dyn Volume> = Arc::new(InMemoryVolume::new("parent").with_local_fs_access());
        Arc::new(ArchiveVolume::new_at(
            parent,
            crate::testing::app_path_of(&self.path),
            ArchiveFormat::Tar(TarCodec::Gzip),
            VolumeHost::detached(),
        ))
    }

    fn inner(&self, rel: &str) -> PathBuf {
        self.path.join(rel)
    }
}

async fn read_dest(dest: &Arc<dyn Volume>, path: &str) -> Result<Vec<u8>, VolumeError> {
    let mut stream = dest
        .open_read_stream(AppPath::from_normalized(path).expect("a canonical path"))
        .await?;
    let mut out = Vec::new();
    while let Some(chunk) = stream.next_chunk().await {
        out.extend_from_slice(&chunk?);
    }
    Ok(out)
}

/// The one-pass extractor writes its files itself rather than going through
/// `stream_pipe_file`, so it needs its own proof that the mode lands. The plan
/// pass is the only one that lists the archive; the data pass has to carry what
/// it recorded, or a script in a `.tar.gz` arrives disarmed while the same
/// script in a `.zip` doesn't.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_sequential_extract_carries_the_executable_bit() {
    use std::os::unix::fs::PermissionsExt;

    let engine = TestOperations::new();

    let fixture = TarGzFixture::from_items(&[
        Item::ExecFile("bin/run.sh", b"#!/bin/sh\n"),
        Item::File("bin/notes.txt", b"nnn"),
    ]);
    let source = fixture.volume();
    let dest_dir = TestDir::new("seq-extract-dest");
    let dest: Arc<dyn Volume> = Arc::new(cmdr_local::LocalPosixVolume::local_folder(
        "Dest",
        dest_dir.to_str().expect("dest path"),
        crate::host::testing::pane_order_host(),
    ));

    let state = make_state(&engine);
    copy_single_path(
        &source,
        &crate::testing::app_path_of(&fixture.inner("bin")),
        Some(true),
        SourceFileFacts::default(),
        &dest,
        &crate::testing::under_root(&*dest, "out"),
        &state,
        &CreatedPaths::default(),
        &LeafProgressLedger::silent_source(Arc::clone(&state)),
        None,
        WriteStaging::Stage,
    )
    .await
    .expect("sequential extract");

    let mode_of = |rel: &str| {
        std::fs::metadata(dest_dir.join(rel))
            .unwrap_or_else(|e| panic!("stat {rel}: {e}"))
            .permissions()
            .mode()
            & 0o777
    };
    assert_eq!(
        mode_of("out/run.sh") & 0o111,
        0o111,
        "the tar header said 0o755, so the extracted script has to run"
    );
    assert_eq!(
        mode_of("out/notes.txt") & 0o111,
        0,
        "and a plain member stays non-executable"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sequential_extract_materializes_a_nested_subtree() {
    let engine = TestOperations::new();
    // A later, chunk-spanning member proves the single decode reaches deep files.
    let big: Vec<u8> = (0..300_000u32).map(|i| (i % 251) as u8).collect();
    let fixture = TarGzFixture::new(&[
        ("docs/a.txt", b"alpha"),
        ("docs/sub/b.txt", b"bravo"),
        ("docs/sub/deep/c.bin", &big),
        // Outside the extracted subtree: must not be materialized.
        ("other/x.txt", b"nope"),
    ]);
    let source = fixture.volume();
    let dest: Arc<dyn Volume> = Arc::new(InMemoryVolume::new("dest"));
    let state = make_state(&engine);

    let bytes = copy_single_path(
        &source,
        &crate::testing::app_path_of(&fixture.inner("docs")),
        Some(true), // source is a directory
        SourceFileFacts::default(),
        &dest,
        &crate::testing::app_path_of(Path::new("/out")),
        &state,
        &CreatedPaths::default(),
        &LeafProgressLedger::silent_source(Arc::clone(&state)),
        None,
        WriteStaging::Stage,
    )
    .await
    .expect("sequential extract");

    assert_eq!(bytes, 5 + 5 + big.len() as u64, "total bytes = the three files");
    assert_eq!(read_dest(&dest, "/out/a.txt").await.unwrap(), b"alpha");
    assert_eq!(read_dest(&dest, "/out/sub/b.txt").await.unwrap(), b"bravo");
    assert_eq!(read_dest(&dest, "/out/sub/deep/c.bin").await.unwrap(), big);
    assert!(
        !dest.exists(cmdr_fs::app_path!("/other/x.txt")).await,
        "files outside the subtree are never extracted"
    );
}

/// The extracted folders keep the archive's dates, set only once the data pass
/// landed every member: the planning pass creates the folders and writes
/// nothing, so dating them there would lose to the members landing after.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sequential_extract_keeps_the_folders_dates() {
    let engine = TestOperations::new();
    let fixture = TarGzFixture::from_items(&[
        Item::Dir("docs/"),
        Item::Dir("docs/sub/"),
        Item::File("docs/a.txt", b"alpha"),
        Item::File("docs/sub/b.txt", b"bravo"),
    ]);
    let source = fixture.volume();
    let dest: Arc<dyn Volume> = Arc::new(InMemoryVolume::new("dest"));
    let state = make_state(&engine);
    // The top-level folder's date arrives the way a copy's does: from the scan.
    let scan = source
        .scan_for_copy(&crate::testing::app_path_of(&fixture.inner("docs")))
        .await
        .expect("scan");

    copy_single_path(
        &source,
        &crate::testing::app_path_of(&fixture.inner("docs")),
        Some(true),
        SourceFileFacts {
            listed_dates: SourceFolderDates {
                modified_at: scan.top_level_modified_at,
                created_at: scan.top_level_created_at,
            },
            ..SourceFileFacts::default()
        },
        &dest,
        &crate::testing::app_path_of(Path::new("/out")),
        &state,
        &CreatedPaths::default(),
        &LeafProgressLedger::silent_source(Arc::clone(&state)),
        None,
        WriteStaging::Stage,
    )
    .await
    .expect("sequential extract");

    for folder in ["/out", "/out/sub"] {
        let listed = dest
            .get_metadata(AppPath::from_normalized(folder).expect("a canonical path"))
            .await
            .unwrap()
            .modified_at;
        assert_eq!(
            listed,
            Some(1_700_000_000),
            "{folder}: the tar header's date must survive"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn compressed_tar_is_sequential_but_zip_is_random() {
    // The routing gate: `copy_single_path` sends a directory source to the
    // one-pass extractor iff `extraction_is_sequential` is true. A compressed tar
    // is; a zip (and a plain tar) is not, so those keep the per-entry walk.
    let targz = TarGzFixture::new(&[("d/a.txt", b"x")]);
    assert!(
        targz
            .volume()
            .extraction_is_sequential(&crate::testing::app_path_of(&targz.inner("d"))),
        "a .tar.gz must take the one-pass path"
    );

    // A zip archive volume over the same-shaped path reports random-access.
    let zip_parent: Arc<dyn Volume> = Arc::new(InMemoryVolume::new("p").with_local_fs_access());
    let zip_vol = ArchiveVolume::new_at(
        zip_parent,
        cmdr_fs::app_path!("/tmp/whatever.zip").to_owned(),
        ArchiveFormat::Zip,
        VolumeHost::detached(),
    );
    assert!(
        !zip_vol.extraction_is_sequential(app_path!("/tmp/whatever.zip/d")),
        "a zip must keep the random-access per-entry path"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sequential_extract_lands_empty_dirs_and_symlinks() {
    let engine = TestOperations::new();
    // The directory structure (including an EMPTY explicit dir with no file
    // members, and a dir entry appearing AFTER a file already inside it) comes
    // from the parsed tree in the plan pass, not the byte stream. A symlink entry
    // carries no data, so it extracts to a benign empty file — the same as the
    // per-entry path.
    let fixture = TarGzFixture::from_items(&[
        Item::File("docs/sub/b.txt", b"bravo"),
        // The explicit `docs/sub/` dir entry arrives AFTER its child above.
        Item::Dir("docs/sub/"),
        // An empty explicit directory with nothing inside it.
        Item::Dir("docs/empty/"),
        Item::Symlink("docs/link", "../../etc/passwd"),
    ]);
    let source = fixture.volume();
    let dest: Arc<dyn Volume> = Arc::new(InMemoryVolume::new("dest"));
    let state = make_state(&engine);

    copy_single_path(
        &source,
        &crate::testing::app_path_of(&fixture.inner("docs")),
        Some(true),
        SourceFileFacts::default(),
        &dest,
        &crate::testing::app_path_of(Path::new("/out")),
        &state,
        &CreatedPaths::default(),
        &LeafProgressLedger::silent_source(Arc::clone(&state)),
        None,
        WriteStaging::Stage,
    )
    .await
    .expect("extract");

    assert_eq!(read_dest(&dest, "/out/sub/b.txt").await.unwrap(), b"bravo");
    assert!(
        dest.is_directory(app_path!("/out/empty")).await.unwrap_or(false),
        "the empty explicit directory lands even with no file members"
    );
    // A symlink entry extracts to an empty file, never a symlink out of the root.
    assert_eq!(
        read_dest(&dest, "/out/link").await.unwrap(),
        Vec::<u8>::new(),
        "a symlink member extracts to a benign empty file"
    );
}

/// A destination that trips a switch the first time a member lands.
///
/// The one-pass extractor's stop checks sit BETWEEN members, so a test has to
/// act at exactly the moment one finishes writing. It used to do that with a
/// completion callback of its own; the engine owns leaf completion now, so the
/// trigger moves to where the bytes actually land — which is also the more
/// honest place, since it is a real write finishing rather than a test hook.
struct StopAfterFirstWrite {
    inner: Arc<InMemoryVolume>,
    writes: Arc<AtomicUsize>,
    on_first: Arc<dyn Fn() + Send + Sync>,
}

impl Volume for StopAfterFirstWrite {
    forward_volume_methods!(inner =>
        name, root, list_directory, get_metadata, exists, is_directory, create_file, create_directory,
        create_directory_all, delete, rename, get_space_info, supports_streaming, supports_export,
        operations_are_local, max_concurrent_ops, scan_for_copy, open_read_stream, supports_unknown_length_writes,
        write_is_single_shot,
        create_directory_errors_on_existing_dir,
        apply_metadata,
        metadata_caps,
    );

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn write_from_stream<'a>(
        &'a self,
        dest: &'a AppPath,
        mode: WriteMode,
        length: StreamLength,
        stream: Box<dyn VolumeReadStream>,
        on_progress: &'a (dyn Fn(StreamWriteProgress) -> ControlFlow<()> + Sync),
    ) -> Pin<Box<dyn Future<Output = Result<StreamWritten, VolumeError>> + Send + 'a>> {
        Box::pin(async move {
            let written = self
                .inner
                .write_from_stream(dest, mode, length, stream, on_progress)
                .await?;
            if self.writes.fetch_add(1, Ordering::SeqCst) == 0 {
                (self.on_first)();
            }
            Ok(written)
        })
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sequential_extract_cancels_between_members() {
    let engine = TestOperations::new();
    let fixture = TarGzFixture::new(&[
        ("docs/a.txt", b"alpha"),
        ("docs/b.txt", b"bravo"),
        ("docs/c.txt", b"charlie"),
    ]);
    let source = fixture.volume();
    let state = make_state(&engine);

    // Cancel right after the FIRST file lands: the data pass's between-member
    // `is_cancelled` check must then stop before writing the second file.
    let completed = Arc::new(AtomicUsize::new(0));
    let inner_dest = Arc::new(InMemoryVolume::new("dest"));
    let dest: Arc<dyn Volume> = Arc::new(StopAfterFirstWrite {
        inner: Arc::clone(&inner_dest),
        writes: Arc::clone(&completed),
        on_first: {
            let state = Arc::clone(&state);
            Arc::new(move || {
                state.intent().set_for_test(OperationIntent::Stopped);
            })
        },
    });

    let result = copy_single_path(
        &source,
        &crate::testing::app_path_of(&fixture.inner("docs")),
        Some(true),
        SourceFileFacts::default(),
        &dest,
        &crate::testing::app_path_of(Path::new("/out")),
        &state,
        &CreatedPaths::default(),
        &LeafProgressLedger::silent_source(Arc::clone(&state)),
        None,
        WriteStaging::Stage,
    )
    .await;

    assert!(
        matches!(
            result,
            Err(PathedVolumeError {
                error: VolumeError::Cancelled(_),
                ..
            })
        ),
        "cancel mid-extract surfaces as Cancelled, got {result:?}"
    );
    assert_eq!(completed.load(Ordering::SeqCst), 1, "exactly one member was written");
    assert_eq!(
        read_dest(&dest, "/out/a.txt").await.unwrap(),
        b"alpha",
        "first file landed"
    );
    assert!(!dest.exists(app_path!("/out/b.txt")).await, "second file never started");
    assert!(!dest.exists(app_path!("/out/c.txt")).await, "third file never started");
}

/// The same boundary honors Pause, and resuming finishes the extract.
///
/// One decode pass over a solid archive can't be re-entered, so the member
/// boundary is the only place this path can stop, and one iteration covers the
/// remainder of the subtree once skipped members are drained through it. Without
/// the gate, "Paused" stood over an extract running to completion.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sequential_extract_pauses_between_members_and_resumes() {
    let engine = TestOperations::new();
    let fixture = TarGzFixture::new(&[
        ("docs/a.txt", b"alpha"),
        ("docs/b.txt", b"bravo"),
        ("docs/c.txt", b"charlie"),
    ]);
    let source = fixture.volume();
    let state = make_state(&engine);

    // Pause right after the FIRST member lands, so the pause is tied to the
    // extract's own progress rather than a wall clock.
    let completed = Arc::new(AtomicUsize::new(0));
    let dest: Arc<dyn Volume> = Arc::new(StopAfterFirstWrite {
        inner: Arc::new(InMemoryVolume::new("dest")),
        writes: Arc::clone(&completed),
        on_first: {
            let state = Arc::clone(&state);
            Arc::new(move || state.pause_gate.pause())
        },
    });
    let source_root = fixture.inner("docs");
    let dest_for_extract = Arc::clone(&dest);
    let state_for_extract = Arc::clone(&state);
    let progress_for_extract = LeafProgressLedger::silent_source(Arc::clone(&state));
    let extractor = tokio::spawn(async move {
        copy_single_path(
            &source,
            &crate::testing::app_path_of(&source_root),
            Some(true),
            SourceFileFacts::default(),
            &dest_for_extract,
            &crate::testing::app_path_of(Path::new("/out")),
            &state_for_extract,
            &CreatedPaths::default(),
            &progress_for_extract,
            None,
            WriteStaging::Stage,
        )
        .await
    });

    cmdr_fs::testing::wait_until_async(Duration::from_secs(5), "the first member to land", || {
        completed.load(Ordering::SeqCst) >= 1
    })
    .await;

    // Parking has no "parked now" signal, so hold a window open: an ungated pass
    // would have decoded the remaining members many times over inside it.
    // allowed-test-sleep: negative assertion over a window; the park has nothing to await.
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(
        completed.load(Ordering::SeqCst),
        1,
        "a paused extract holds at the member boundary"
    );
    assert!(
        !dest.exists(app_path!("/out/b.txt")).await,
        "the second member hasn't been written"
    );

    state.pause_gate.resume();

    let bytes = tokio::time::timeout(Duration::from_secs(10), extractor)
        .await
        .expect("a resumed extract finishes")
        .expect("the extract task joins")
        .expect("sequential extract");
    assert_eq!(bytes, 5 + 5 + 7, "every member's bytes land once the user resumes");
    assert_eq!(read_dest(&dest, "/out/b.txt").await.unwrap(), b"bravo");
    assert_eq!(read_dest(&dest, "/out/c.txt").await.unwrap(), b"charlie");
}

/// Extracting from a solid archive reserves every clashing ` (N)` name in the
/// PLAN pass, then streams in one decode pass. A write that fails partway leaves
/// every reservation it hadn't filled yet, and none of them may stay behind as
/// an empty file the user never asked for.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_sequential_extract_takes_back_every_unfilled_reservation() {
    use super::super::faulty_volume::{FaultyOp, FaultyVolume};
    use crate::event_sinks::CollectorEventSink;
    use crate::types::{ConflictResolution, VolumeCopyConfig};
    use cmdr_local::LocalPosixVolume;

    let engine = TestOperations::new();

    let fixture = TarGzFixture::new(&[("album/a.txt", b"incoming a"), ("album/b.txt", b"incoming b")]);
    let source = fixture.volume();
    let dest_dir = TestDir::new("seq-extract-reservations");
    std::fs::create_dir(dest_dir.join("album")).unwrap();
    std::fs::write(dest_dir.join("album/a.txt"), b"the user's a").unwrap();
    std::fs::write(dest_dir.join("album/b.txt"), b"the user's b").unwrap();
    let dest = FaultyVolume::wrapping(Arc::new(LocalPosixVolume::local_folder(
        "Dest",
        dest_dir.to_str().expect("dest path"),
        crate::host::testing::pane_order_host(),
    )))
    .failing_call(
        FaultyOp::WriteFromStream,
        1,
        VolumeError::IoError {
            message: "simulated write failure".into(),
            raw_os_error: None,
        },
    )
    .arc();

    let result = super::super::copy::copy_volumes_with_progress(
        Arc::new(CollectorEventSink::new()),
        "op-seq-extract-reservations",
        &make_state(&engine),
        source,
        &crate::testing::app_paths_of(&[fixture.inner("album")]),
        Arc::clone(&dest) as Arc<dyn Volume>,
        &crate::testing::app_path_of(Path::new("/")),
        &VolumeCopyConfig {
            // Rename is what reserves the ` (N)` placeholders.
            conflict_resolution: ConflictResolution::Rename,
            progress_interval_ms: 0,
            ..VolumeCopyConfig::default()
        },
    )
    .await;

    assert!(dest.fault_fired(FaultyOp::WriteFromStream));
    assert!(result.is_err(), "the failed write fails the extract: {result:?}");
    let mut names: Vec<String> = cmdr_fs::dir_read::read_dir(dest_dir.join("album"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
        .collect();
    names.sort();
    assert_eq!(
        names,
        vec!["a.txt".to_string(), "b.txt".to_string()],
        "no reservation may outlive the extract that never filled it"
    );
}

/// A source that hides one member from the one-pass extractor: everything else
/// forwards to the real archive, so the plan pass sees the full tree.
struct DropsAMember {
    inner: Arc<dyn Volume>,
    dropped: &'static str,
}

/// The extractor half of [`DropsAMember`]: skips the member whose path ends in
/// `dropped`, as a producer that silently misses a wanted file would.
struct DroppingExtract {
    inner: Box<dyn cmdr_fs::volume::SequentialExtract>,
    dropped: &'static str,
}

impl cmdr_fs::volume::SequentialExtract for DroppingExtract {
    fn step(&mut self) -> Pin<Box<dyn Future<Output = Result<cmdr_fs::volume::ExtractStep, VolumeError>> + Send + '_>> {
        Box::pin(async move {
            loop {
                match self.inner.step().await? {
                    cmdr_fs::volume::ExtractStep::File(file) if file.source_path.as_str().ends_with(self.dropped) => {}
                    other => return Ok(other),
                }
            }
        })
    }

    fn current_stream(&self) -> Box<dyn VolumeReadStream> {
        self.inner.current_stream()
    }
}

impl Volume for DropsAMember {
    forward_volume_methods!(inner =>
        name, root, list_directory, get_metadata, exists, is_directory, create_file, create_directory,
        create_directory_all, delete, rename, get_space_info, supports_streaming, supports_export,
        operations_are_local, max_concurrent_ops, scan_for_copy, open_read_stream, supports_unknown_length_writes,
        write_is_single_shot, metadata_caps, folder_metadata,
    );

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn extraction_is_sequential(&self, path: &AppPath) -> bool {
        self.inner.extraction_is_sequential(path)
    }

    fn open_sequential_extract<'a>(
        &'a self,
        paths: &'a [app_path::AppPathBuf],
    ) -> Pin<Box<dyn Future<Output = Result<Box<dyn cmdr_fs::volume::SequentialExtract>, VolumeError>> + Send + 'a>>
    {
        Box::pin(async move {
            let inner = self.inner.open_sequential_extract(paths).await?;
            Ok(Box::new(DroppingExtract {
                inner,
                dropped: self.dropped,
            }) as Box<dyn cmdr_fs::volume::SequentialExtract>)
        })
    }
}

/// A producer that ends cleanly with a planned file never delivered fails the
/// copy, naming that file, rather than reporting success with it missing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_member_the_producer_never_delivers_fails_the_extract() {
    let engine = TestOperations::new();
    let fixture = TarGzFixture::new(&[
        ("docs/a.txt", b"alpha"),
        ("docs/b.txt", b"bravo"),
        ("docs/c.txt", b"charlie"),
    ]);
    let source: Arc<dyn Volume> = Arc::new(DropsAMember {
        inner: fixture.volume(),
        dropped: "docs/b.txt",
    });
    let dest: Arc<dyn Volume> = Arc::new(InMemoryVolume::new("dest"));
    let state = make_state(&engine);

    let result = copy_single_path(
        &source,
        &crate::testing::app_path_of(&fixture.inner("docs")),
        Some(true),
        SourceFileFacts::default(),
        &dest,
        &crate::testing::app_path_of(Path::new("/out")),
        &state,
        &CreatedPaths::default(),
        &LeafProgressLedger::silent_source(Arc::clone(&state)),
        None,
        WriteStaging::Stage,
    )
    .await;

    match result {
        Err(PathedVolumeError {
            error: VolumeError::NotFound(missing),
            ..
        }) => assert!(missing.ends_with("docs/b.txt"), "names the missing member: {missing}"),
        other => panic!("a copy with a member missing must fail typed, got {other:?}"),
    }
    assert!(
        !dest.exists(app_path!("/out/b.txt")).await,
        "nothing at the dropped name"
    );
}

/// Every regular file under `dir`, recursively, as paths relative to it.
fn files_under(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut pending = vec![dir.to_path_buf()];
    while let Some(at) = pending.pop() {
        for entry in cmdr_fs::dir_read::read_dir(&at).expect("read dir") {
            let path = entry.expect("entry").path();
            if path.is_dir() {
                pending.push(path);
            } else {
                out.push(path.strip_prefix(dir).expect("under dir").to_path_buf());
            }
        }
    }
    out
}

/// A RAR member whose compressed data is damaged near its end fails AFTER many
/// chunks went out (the decoder or the CRC finds it late), and the copy lands
/// nothing: no partial file at the final name, no staging temp left behind.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_late_corrupt_rar_member_lands_no_partial_file() {
    use cmdr_local::LocalPosixVolume;

    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../cmdr-archive/test-fixtures/rar/cmdr5_two_blocks.rar");
    let mut bytes = std::fs::read(fixture).expect("read the fixture");
    // `big_notes.txt`'s 40,365 packed bytes start at offset 71 (`lsar -L`); this
    // byte sits in the second of its two blocks, about 8 MB into the output.
    bytes[71 + 40_000] ^= 0x55;
    let source_dir = TestDir::new("seq-extract-rar-corrupt-src");
    let archive = source_dir.join("damaged.rar");
    std::fs::write(&archive, bytes).expect("write the archive");
    let source: Arc<dyn Volume> = Arc::new(ArchiveVolume::new_at(
        Arc::new(InMemoryVolume::new("parent").with_local_fs_access()),
        crate::testing::app_path_of(&archive),
        ArchiveFormat::Rar,
        VolumeHost::detached(),
    ));
    let dest_dir = TestDir::new("seq-extract-rar-corrupt-dest");
    let dest: Arc<dyn Volume> = Arc::new(LocalPosixVolume::local_folder(
        "Dest",
        dest_dir.to_str().expect("dest path"),
        crate::host::testing::pane_order_host(),
    ));
    let engine = TestOperations::new();
    let state = make_state(&engine);

    let result = copy_single_path(
        &source,
        &crate::testing::app_path_of(&archive),
        Some(true),
        SourceFileFacts::default(),
        &dest,
        &crate::testing::app_path_of(Path::new("/out")),
        &state,
        &CreatedPaths::default(),
        &LeafProgressLedger::silent_source(Arc::clone(&state)),
        None,
        WriteStaging::Stage,
    )
    .await;

    // `Corrupt` reaches the engine as a typed damaged archive, never retried.
    assert!(
        matches!(
            result,
            Err(PathedVolumeError {
                error: VolumeError::ArchiveDamaged(_),
                ..
            })
        ),
        "a damaged member fails the copy: {result:?}"
    );
    assert_eq!(files_under(&dest_dir), Vec::<PathBuf>::new(), "nothing landed");
}
