//! How a whole copy reads a SEQUENTIAL archive (a compressed tar here; 7z, cab,
//! and RAR take the same route): a folder through one one-pass extract, and a
//! selection of several top-level files through one one-pass extract too, rather
//! than one prefix-decoding read per file. Counted at the source volume, through
//! `copy_volumes_with_progress`, so the drivers' routing is what's pinned.
#![cfg(unix)] // POSIX-only cells: `LocalPosixVolume`, POSIX modes, or errnos (windows-port plan, tasks 35 and 36).

use std::future::Future;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::super::copy_volumes_with_progress;
use crate::event_sinks::CollectorEventSink;
use crate::forward_volume_methods;
use crate::state::WriteOperationState;
use crate::testing::TestOperations;
use crate::types::VolumeCopyConfig;
use cmdr_archive::{ArchiveFormat, ArchiveVolume, TarCodec};
use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::TestDir;
use cmdr_fs::volume::host::VolumeHost;
use cmdr_fs::volume::{InMemoryVolume, SequentialExtract, Volume, VolumeError, VolumeReadStream};

fn make_state(engine: &TestOperations) -> Arc<WriteOperationState> {
    Arc::new(engine.new_operation_state(Duration::from_millis(50)))
}

/// A `.tar.gz` holding `files`, written to a fresh directory.
fn targz(files: &[(&str, &[u8])]) -> (TestDir, PathBuf) {
    let mut builder = ::tar::Builder::new(Vec::new());
    for (name, data) in files {
        let mut header = ::tar::Header::new_ustar();
        header.set_size(data.len() as u64);
        header.set_mode(0o644);
        header.set_mtime(1_700_000_000);
        header.set_cksum();
        builder.append_data(&mut header, name, *data).expect("append");
    }
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    gz.write_all(&builder.into_inner().expect("tar")).expect("gzip");
    let dir = TestDir::new("seq-batch");
    let path = dir.join("bundle.tar.gz");
    std::fs::write(&path, gz.finish().expect("gzip")).expect("write");
    (dir, path)
}

/// The archive volume, counting how its files are read: per-file streams, and
/// one-pass extracts with the paths each was asked for.
struct Counting {
    inner: Arc<dyn Volume>,
    streams: AtomicUsize,
    extracts: Mutex<Vec<Vec<AppPathBuf>>>,
}

impl Volume for Counting {
    forward_volume_methods!(inner =>
        name, root, list_directory, get_metadata, exists, is_directory, get_space_info, supports_streaming,
        max_concurrent_ops, scan_for_copy, scan_for_copy_batch, metadata_caps, folder_metadata, entry_kind,
        links_land_last, read_link_target,
    );

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn extraction_is_sequential(&self, path: &AppPath) -> bool {
        self.inner.extraction_is_sequential(path)
    }

    fn open_read_stream<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<Box<dyn VolumeReadStream>, VolumeError>> + Send + 'a>> {
        self.streams.fetch_add(1, Ordering::Relaxed);
        self.inner.open_read_stream(path)
    }

    fn open_sequential_extract<'a>(
        &'a self,
        paths: &'a [AppPathBuf],
    ) -> Pin<Box<dyn Future<Output = Result<Box<dyn SequentialExtract>, VolumeError>> + Send + 'a>> {
        self.extracts.lock_ignore_poison().push(paths.to_vec());
        self.inner.open_sequential_extract(paths)
    }

    fn sequential_extract_order<'a>(
        &'a self,
        paths: &'a [AppPathBuf],
    ) -> Pin<Box<dyn Future<Output = Vec<AppPathBuf>> + Send + 'a>> {
        self.inner.sequential_extract_order(paths)
    }
}

struct Fixture {
    _dir: TestDir,
    archive: PathBuf,
    source: Arc<Counting>,
}

fn fixture() -> Fixture {
    let (dir, archive) = targz(&[
        ("a.txt", b"alpha"),
        ("b.txt", b"bravo"),
        ("docs/x.txt", b"x-ray"),
        ("docs/y.txt", b"yankee"),
        ("c.txt", b"charlie"),
    ]);
    fixture_over(dir, archive, ArchiveFormat::Tar(TarCodec::Gzip))
}

fn fixture_over(dir: TestDir, archive: PathBuf, format: ArchiveFormat) -> Fixture {
    let parent: Arc<dyn Volume> = Arc::new(InMemoryVolume::new("parent").with_local_fs_access());
    let inner: Arc<dyn Volume> = Arc::new(ArchiveVolume::new_at(
        parent,
        crate::testing::app_path_of(&archive),
        format,
        VolumeHost::detached(),
    ));
    Fixture {
        _dir: dir,
        archive,
        source: Arc::new(Counting {
            inner,
            streams: AtomicUsize::new(0),
            extracts: Mutex::new(Vec::new()),
        }),
    }
}

/// Copies `inner` paths of the fixture's archive to `/` on a fresh in-memory
/// destination, returning it.
async fn copy_out(fixture: &Fixture, inner: &[&str]) -> Arc<dyn Volume> {
    let (dest, copied) = try_copy_out(fixture, inner).await;
    copied.expect("the copy succeeds");
    dest
}

/// [`copy_out`], handing back the copy's outcome beside the destination.
async fn try_copy_out(
    fixture: &Fixture,
    inner: &[&str],
) -> (Arc<dyn Volume>, Result<(), super::super::transfer_error::WriteFailure>) {
    let dest: Arc<dyn Volume> = Arc::new(InMemoryVolume::new("dest").with_space_info(10_000_000, 10_000_000));
    let config = VolumeCopyConfig {
        progress_interval_ms: 0,
        ..VolumeCopyConfig::default()
    };
    let copied = copy_into(fixture, inner, &dest, &config, Arc::new(CollectorEventSink::new())).await;
    (dest, copied)
}

/// Copies `inner` paths of the fixture's archive to `/` on `dest` under
/// `config`, reporting to `events`.
async fn copy_into(
    fixture: &Fixture,
    inner: &[&str],
    dest: &Arc<dyn Volume>,
    config: &VolumeCopyConfig,
    events: Arc<CollectorEventSink>,
) -> Result<(), super::super::transfer_error::WriteFailure> {
    let engine = TestOperations::new();
    // `""` is the archive itself, copied as a folder.
    let sources: Vec<PathBuf> = inner
        .iter()
        .map(|rel| match *rel {
            "" => fixture.archive.clone(),
            rel => fixture.archive.join(rel),
        })
        .collect();
    copy_volumes_with_progress(
        events,
        "seq-batch-op",
        &make_state(&engine),
        Arc::clone(&fixture.source) as Arc<dyn Volume>,
        &crate::testing::app_paths_of(&sources),
        Arc::clone(dest),
        &crate::testing::app_path_of(Path::new("/")),
        config,
    )
    .await
}

async fn read(dest: &Arc<dyn Volume>, path: &str) -> Vec<u8> {
    let mut stream = dest
        .open_read_stream(AppPath::from_normalized(path).expect("a canonical path"))
        .await
        .unwrap_or_else(|e| panic!("{path}: {e:?}"));
    let mut out = Vec::new();
    while let Some(chunk) = stream.next_chunk().await {
        out.extend_from_slice(&chunk.expect("chunk"));
    }
    out
}

/// A folder copies through ONE one-pass extract, no per-file reads, asking for
/// exactly the files the plan kept.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_copies_through_one_extract_of_the_files_its_plan_kept() {
    let fixture = fixture();
    let dest = copy_out(&fixture, &["docs"]).await;
    assert_eq!(read(&dest, "/docs/x.txt").await, b"x-ray");
    assert_eq!(read(&dest, "/docs/y.txt").await, b"yankee");
    assert_eq!(fixture.source.streams.load(Ordering::Relaxed), 0, "no per-file read");
    let extracts = fixture.source.extracts.lock_ignore_poison().clone();
    assert_eq!(extracts.len(), 1, "one decode pass");
    let mut asked: Vec<String> = extracts[0].iter().map(|p| p.as_str().to_string()).collect();
    asked.sort();
    let archive = fixture.archive.to_str().expect("utf-8");
    assert_eq!(
        asked,
        [format!("{archive}/docs/x.txt"), format!("{archive}/docs/y.txt")]
    );
}

/// Three top-level FILES out of one sequential archive decode in one pass, in
/// one extract asking for exactly those three, with no per-file read, so F5 on
/// twenty files of a solid archive doesn't decode its prefix twenty times.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn several_selected_files_copy_through_one_extract() {
    let fixture = fixture();
    let dest = copy_out(&fixture, &["a.txt", "b.txt", "c.txt"]).await;
    assert_eq!(read(&dest, "/a.txt").await, b"alpha");
    assert_eq!(read(&dest, "/b.txt").await, b"bravo");
    assert_eq!(read(&dest, "/c.txt").await, b"charlie");
    assert_eq!(fixture.source.streams.load(Ordering::Relaxed), 0, "no per-file read");
    let extracts = fixture.source.extracts.lock_ignore_poison().clone();
    assert_eq!(extracts.len(), 1, "one decode pass for the three files");
    assert_eq!(extracts[0].len(), 3);
}

/// A `.tar.gz` whose members run against their name order (`z`, `m`, `a`),
/// which is the order the driver takes top-level files in.
fn reversed_fixture() -> Fixture {
    let (dir, archive) = targz(&[("z.txt", b"zulu"), ("m.txt", b"mike"), ("a.txt", b"alpha")]);
    fixture_over(dir, archive, ArchiveFormat::Tar(TarCodec::Gzip))
}

/// Files selected against their archive order still decode in ONE pass: the
/// driver starts the batched files in archive order, so none is a file the
/// stream already went by (which would read alone, re-decoding its prefix).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn files_selected_against_their_archive_order_decode_once() {
    let fixture = reversed_fixture();
    let dest = copy_out(&fixture, &["a.txt", "m.txt", "z.txt"]).await;
    assert_eq!(read(&dest, "/a.txt").await, b"alpha");
    assert_eq!(read(&dest, "/m.txt").await, b"mike");
    assert_eq!(read(&dest, "/z.txt").await, b"zulu");
    assert_eq!(
        fixture.source.streams.load(Ordering::Relaxed),
        0,
        "no file the pass went by read alone"
    );
    assert_eq!(fixture.source.extracts.lock_ignore_poison().len(), 1, "one decode pass");
}

/// The archive-order start keeps each file's own conflict answer: a Skip on the
/// middle member keeps the user's file, its neighbors land from the one pass,
/// and each file reports its own outcome, in the order the copy ran them.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_skip_still_applies_per_file_in_archive_order() {
    use crate::types::{ConflictResolution, SourceItemOutcome};
    use cmdr_fs::app_path;

    let fixture = reversed_fixture();
    let dest: Arc<dyn Volume> = Arc::new(InMemoryVolume::new("dest").with_space_info(10_000_000, 10_000_000));
    dest.create_file(app_path!("/m.txt"), b"keep me")
        .await
        .expect("the conflict");
    let config = VolumeCopyConfig {
        progress_interval_ms: 0,
        conflict_resolution: ConflictResolution::Skip,
        ..VolumeCopyConfig::default()
    };
    let events = Arc::new(CollectorEventSink::new());
    copy_into(
        &fixture,
        &["a.txt", "m.txt", "z.txt"],
        &dest,
        &config,
        Arc::clone(&events),
    )
    .await
    .expect("the copy succeeds");

    assert_eq!(read(&dest, "/m.txt").await, b"keep me", "the skip kept the user's file");
    assert_eq!(read(&dest, "/a.txt").await, b"alpha");
    assert_eq!(read(&dest, "/z.txt").await, b"zulu");
    assert_eq!(fixture.source.streams.load(Ordering::Relaxed), 0, "no per-file read");
    assert_eq!(fixture.source.extracts.lock_ignore_poison().len(), 1, "one decode pass");
    let outcomes: Vec<(String, SourceItemOutcome)> = events
        .source_items_done
        .lock_ignore_poison()
        .iter()
        .map(|e| {
            let name = Path::new(&e.source_path).file_name().expect("a name");
            (name.to_string_lossy().into_owned(), e.outcome)
        })
        .collect();
    let done_names: Vec<&str> = outcomes
        .iter()
        .filter(|(_, o)| matches!(o, SourceItemOutcome::Done))
        .map(|(n, _)| n.as_str())
        .collect();
    assert_eq!(done_names, ["z.txt", "a.txt"], "landed in archive order: {outcomes:?}");
    assert!(
        outcomes
            .iter()
            .any(|(n, o)| n == "m.txt" && matches!(o, SourceItemOutcome::Skipped)),
        "m.txt reports its own skip: {outcomes:?}"
    );
}

/// One selected file is its own single decode: it keeps the per-file pipe.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_selected_file_keeps_the_per_file_read() {
    let fixture = fixture();
    let dest = copy_out(&fixture, &["b.txt"]).await;
    assert_eq!(read(&dest, "/b.txt").await, b"bravo");
    assert_eq!(fixture.source.streams.load(Ordering::Relaxed), 1);
    assert!(fixture.source.extracts.lock_ignore_poison().is_empty());
}

/// A folder holding a RAR entry of unknown size (`rar -si`) copies whole: the
/// sized file rides the one pass, and the unsized one, whose length a one-pass
/// write can't declare, takes the per-file pipe's unknown-length path.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_with_an_entry_of_unknown_size_reads_that_one_alone() {
    let dir = TestDir::new("seq-batch-unknown");
    let archive = dir.join("unknown.rar");
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../cmdr-archive/test-fixtures/rar");
    std::fs::copy(fixtures.join("patched5_unknown_size.rar"), &archive).expect("copy the fixture");
    let fixture = fixture_over(dir, archive, ArchiveFormat::Rar);
    let dest = copy_out(&fixture, &[""]).await;

    let extracts = fixture.source.extracts.lock_ignore_poison().clone();
    let streams = fixture.source.streams.load(Ordering::Relaxed);
    let story_in_archive = fixture.archive.join("story.txt");
    let story = read(&fixture.source.inner, story_in_archive.to_str().expect("utf-8")).await;
    assert!(story.len() > 1_000, "the real story, never an empty file");
    assert_eq!(read(&dest, "/unknown.rar/story.txt").await, story);
    assert_eq!(read(&dest, "/unknown.rar/notes.txt").await.len(), 51);
    assert_eq!(extracts.len(), 1);
    assert!(
        extracts[0].len() == 1 && extracts[0][0].as_str().ends_with("/notes.txt"),
        "the pass asks for the sized file only: {extracts:?}"
    );
    assert!(streams >= 1, "story.txt read alone");
}

/// A folder holding RAR symlinks copies whole, though the one pass has nothing to give for
/// them: they're made after it (`links_last.rs`), and here, where the destination holds no
/// links, they're left out.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_holding_rar_symlinks_copies_whole() {
    let dir = TestDir::new("seq-batch-symlink");
    let archive = dir.join("links.rar");
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../cmdr-archive/test-fixtures/rar");
    std::fs::copy(fixtures.join("rar5_symlink.rar"), &archive).expect("copy the fixture");
    let fixture = fixture_over(dir, archive, ArchiveFormat::Rar);
    let dest = copy_out(&fixture, &[""]).await;
    assert_eq!(read(&dest, "/links.rar/file.txt").await.len(), 5);
    assert!(!dest.exists(cmdr_fs::app_path!("/links.rar/dirlink")).await);
}

/// F5 on two files of a solid RAR whose member BETWEEN them is damaged: the
/// first file's bytes were fine, so it lands, and only the copy of the second
/// (which must decode through the damage) fails. A member's stream ends on its
/// own integrity verdict, so the dropped member's error belongs to the extract,
/// ❌ never to the finished file before it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_damaged_member_between_two_selected_files_fails_only_the_file_after_it() {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../cmdr-archive/test-fixtures/rar");
    let intact = std::fs::read(fixtures.join("cmdr5_solid.rar")).expect("the fixture");
    // `docs/guide.txt`'s packed bytes, between `docs/extra.txt` and `story.txt`.
    let damaged = cmdr_archive::test_fixtures::damage_rar_member(&intact, "docs/guide.txt");
    let dir = TestDir::new("seq-batch-damaged");
    let (good, bad) = (dir.join("good.rar"), dir.join("bad.rar"));
    std::fs::write(&good, &intact).expect("write");
    std::fs::write(&bad, damaged).expect("write");
    let reference = fixture_over(TestDir::new("seq-batch-reference"), good, ArchiveFormat::Rar);
    let extra = read(
        &reference.source.inner,
        reference.archive.join("docs/extra.txt").to_str().expect("utf-8"),
    )
    .await;

    let fixture = fixture_over(dir, bad, ArchiveFormat::Rar);
    let (dest, copied) = try_copy_out(&fixture, &["docs/extra.txt", "story.txt"]).await;
    assert!(copied.is_err(), "story.txt decodes through the damage");
    assert_eq!(
        read(&dest, "/extra.txt").await,
        extra,
        "the file before the damage landed whole"
    );
    assert_eq!(
        fixture.source.extracts.lock_ignore_poison().len(),
        1,
        "through the one pass"
    );
}

/// F5 on two files of a NON-solid RAR whose first one is skipped on a conflict:
/// nobody asks the batch for it, so the pass lets it go and the archive seeks
/// past it. Counted at the archive's remote parent: a few chunks of the 8 MiB
/// file are read, ❌ never all of it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_skipped_on_a_conflict_is_seeked_past_not_decoded() {
    use crate::types::ConflictResolution;
    use cmdr_fs::app_path;

    const BIG: usize = 8 << 20;
    let big: Vec<u8> = (0..BIG).map(|i| (i % 251) as u8).collect();
    let rar = cmdr_archive::test_fixtures::build_stored_rar(&[("big.bin", &big), ("small.txt", b"small")]);
    let parent = Arc::new(InMemoryVolume::new("parent"));
    parent
        .create_file(app_path!("/set.rar"), &rar)
        .await
        .expect("seed the archive");
    let source: Arc<dyn Volume> = Arc::new(ArchiveVolume::new_at(
        Arc::clone(&parent) as Arc<dyn Volume>,
        cmdr_fs::app_path!("/set.rar").to_owned(),
        ArchiveFormat::Rar,
        VolumeHost::detached(),
    ));
    let dest: Arc<dyn Volume> = Arc::new(InMemoryVolume::new("dest").with_space_info(100_000_000, 100_000_000));
    dest.create_file(app_path!("/big.bin"), b"keep me")
        .await
        .expect("the conflict");
    let read_before: usize = parent.read_range_log().iter().map(|(_, len)| len).sum();

    let engine = TestOperations::new();
    let config = VolumeCopyConfig {
        progress_interval_ms: 0,
        conflict_resolution: ConflictResolution::Skip,
        ..VolumeCopyConfig::default()
    };
    copy_volumes_with_progress(
        Arc::new(CollectorEventSink::new()),
        "seq-batch-skip",
        &make_state(&engine),
        source,
        &[
            app_path!("/set.rar/big.bin").to_owned(),
            app_path!("/set.rar/small.txt").to_owned(),
        ],
        Arc::clone(&dest),
        app_path!("/"),
        &config,
    )
    .await
    .expect("the copy succeeds");

    assert_eq!(read(&dest, "/small.txt").await, b"small");
    assert_eq!(
        read(&dest, "/big.bin").await,
        b"keep me",
        "the skip kept the user's file"
    );
    let read_during: usize = parent.read_range_log().iter().map(|(_, len)| len).sum::<usize>() - read_before;
    assert!(
        read_during < BIG / 4,
        "the skipped file was read through; bytes read: {read_during}"
    );
}

/// A tar of `files`, then hard links (name and target), packed as `codec` says.
fn tar_with_links(codec: TarCodec, files: &[(&str, &[u8])], links: &[(&str, &str)]) -> Fixture {
    let mut builder = ::tar::Builder::new(Vec::new());
    for (name, data) in files {
        let mut header = ::tar::Header::new_ustar();
        header.set_size(data.len() as u64);
        header.set_mode(0o644);
        builder.append_data(&mut header, name, *data).expect("append");
    }
    for (name, target) in links {
        let mut header = ::tar::Header::new_ustar();
        header.set_entry_type(::tar::EntryType::Link);
        header.set_size(0);
        header.set_mode(0o644);
        builder.append_link(&mut header, name, target).expect("append a link");
    }
    let plain = builder.into_inner().expect("tar");
    let bytes = if codec == TarCodec::Plain {
        plain
    } else {
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        gz.write_all(&plain).expect("gzip");
        gz.finish().expect("gzip")
    };
    let dir = TestDir::new("tar-hard-links");
    let archive = dir.join("bundle.archive");
    std::fs::write(&archive, bytes).expect("write");
    fixture_over(dir, archive, ArchiveFormat::Tar(codec))
}

/// Hard links leave a tar as files of their own with their target's bytes: alone,
/// next to it, and in a folder without it (getcmdr/cmdr#2313).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_tars_hard_links_copy_out_as_whole_files() {
    for codec in [TarCodec::Plain, TarCodec::Gzip] {
        let fixture = tar_with_links(
            codec,
            &[("a/one.txt", b"contents"), ("b/plain.txt", b"plain")],
            &[("b/two.txt", "a/one.txt"), ("three.txt", "b/two.txt")],
        );
        for (selected, landed) in [
            (vec!["three.txt"], vec!["/three.txt"]),
            (vec!["a", "three.txt"], vec!["/a/one.txt", "/three.txt"]),
            (vec!["b"], vec!["/b/two.txt"]),
        ] {
            let dest = copy_out(&fixture, &selected).await;
            for path in landed {
                assert_eq!(read(&dest, path).await, b"contents", "{codec:?} {selected:?} {path}");
            }
        }
    }
}

/// On a real disk they're separate files: editing one leaves the other alone, and
/// no archive decides that two names are one file.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_tars_hard_links_are_never_links_on_disk() {
    use std::os::unix::fs::MetadataExt;

    let fixture = tar_with_links(TarCodec::Gzip, &[("d/one", b"contents")], &[("d/two", "d/one")]);
    let out = TestDir::new("tar-hard-links-out");
    let dest: Arc<dyn Volume> = Arc::new(cmdr_local::LocalPosixVolume::local_folder(
        "Dest",
        out.to_str().expect("a UTF-8 path"),
        crate::host::testing::pane_order_host(),
    ));
    let events = Arc::new(CollectorEventSink::new());
    copy_into(&fixture, &["d"], &dest, &VolumeCopyConfig::default(), events)
        .await
        .expect("the copy succeeds");
    for name in ["one", "two"] {
        let landed = out.join("d").join(name);
        assert_eq!(std::fs::read(&landed).expect("read"), b"contents");
        assert_eq!(std::fs::metadata(&landed).expect("stat").nlink(), 1, "{name}");
    }
}

/// A link whose target isn't in the archive fails its copy, and no empty file
/// takes its name.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_hard_link_that_leads_nowhere_fails_the_copy_and_lands_nothing() {
    use crate::types::WriteOperationError;
    use cmdr_fs::app_path;

    for codec in [TarCodec::Plain, TarCodec::Gzip] {
        let fixture = tar_with_links(codec, &[("d/ok", b"fine")], &[("d/lost", "nope")]);
        for (selected, lost) in [("d", app_path!("/d/lost")), ("d/lost", app_path!("/lost"))] {
            let (dest, copied) = try_copy_out(&fixture, &[selected]).await;
            let failure = copied.expect_err("the copy says so");
            assert!(
                matches!(&failure.error, WriteOperationError::ArchiveEntryDamaged { path, .. } if path.ends_with("d/lost")),
                "{codec:?} {selected}: {failure:?}"
            );
            assert!(!dest.exists(lost).await, "{codec:?} {selected}: nothing at its name");
        }
    }
}

/// Every name takes its size on the destination, so links to one file can't slip
/// past the space check.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn hard_links_count_at_their_full_size_against_the_free_space() {
    use crate::types::WriteOperationError;

    let big = vec![1u8; 4_000];
    let fixture = tar_with_links(
        TarCodec::Gzip,
        &[("d/0", &big)],
        &[("d/1", "d/0"), ("d/2", "d/0"), ("d/3", "d/0")],
    );
    let dest: Arc<dyn Volume> = Arc::new(InMemoryVolume::new("dest").with_space_info(10_000, 10_000));
    let events = Arc::new(CollectorEventSink::new());
    let failure = copy_into(&fixture, &["d"], &dest, &VolumeCopyConfig::default(), events)
        .await
        .expect_err("16,000 bytes don't fit in 10,000");
    assert!(
        matches!(
            failure.error,
            WriteOperationError::InsufficientSpace { required: 16_000, .. }
        ),
        "{failure:?}"
    );
}

/// A sparse file takes its whole size on the destination, holes included, and a
/// small hostile tar can claim any: four names of 2^62 bytes each add up to 2^64,
/// which a sum that wrapped round would take for nothing at all.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sparse_files_count_with_their_holes_against_the_free_space() {
    use crate::types::WriteOperationError;

    const HUGE: u64 = 1 << 62;
    let mut builder = ::tar::Builder::new(Vec::new());
    builder
        .append_pax_extensions([
            ("GNU.sparse.size", HUGE.to_string().as_bytes()),
            ("GNU.sparse.map", format!("0,8,{HUGE},0").as_bytes()),
        ])
        .expect("append the map");
    let mut header = ::tar::Header::new_ustar();
    header.set_size(8);
    header.set_mode(0o644);
    builder
        .append_data(&mut header, "d/0", b"contents".as_slice())
        .expect("append");
    for name in ["d/1", "d/2", "d/3"] {
        let mut header = ::tar::Header::new_ustar();
        header.set_entry_type(::tar::EntryType::Link);
        header.set_size(0);
        header.set_mode(0o644);
        builder.append_link(&mut header, name, "d/0").expect("append a link");
    }
    let dir = TestDir::new("tar-sparse");
    let archive = dir.join("bundle.archive");
    std::fs::write(&archive, builder.into_inner().expect("tar")).expect("write");
    let fixture = fixture_over(dir, archive, ArchiveFormat::Tar(TarCodec::Plain));

    for selected in [vec!["d"], vec!["d/0", "d/1", "d/2", "d/3"]] {
        let dest: Arc<dyn Volume> = Arc::new(InMemoryVolume::new("dest").with_space_info(10_000, 10_000));
        let events = Arc::new(CollectorEventSink::new());
        let failure = copy_into(&fixture, &selected, &dest, &VolumeCopyConfig::default(), events)
            .await
            .expect_err("that doesn't fit in 10,000 bytes");
        assert!(
            matches!(
                failure.error,
                WriteOperationError::InsufficientSpace { required: u64::MAX, .. }
            ),
            "{selected:?}: {failure:?}"
        );
    }
}
