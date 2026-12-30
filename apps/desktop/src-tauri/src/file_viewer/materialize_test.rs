//! Tests for preview-in-zip temp-extraction (`materialize`).

use cmdr_fs::app_path::AppPath;
use cmdr_fs::testing::{app_path_of_native, app_path_of_wire, test_volume_id};
use cmdr_fs::volume::root_volume_id;
use std::io::Write as _;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use super::ViewerError;
use super::materialize::{
    PREVIEW_CAP_BYTES, extract_if_routed_with, init_materialize_dir, is_orphan_temp_name, materialize_cancellable_in,
    materialize_for_viewer_with, reap_orphan_temps, stream_member_to_temp_in,
};
use super::volume_error::map_volume_error;
use crate::file_system::volume::RoutedKind;
use crate::file_system::volume::VolumeError;
use crate::file_viewer::app_viewer as viewer;
use cmdr_viewer::preview_temp::StreamedMember;

/// Serializes the tests that drive `open_session` (they share the process-wide extract
/// dir set by `init_materialize_dir`).
static SERIAL: Mutex<()> = Mutex::new(());

/// Registers a real local-FS "root" volume so `resolve("root", …)` finds a parent for
/// the on-demand `ArchiveVolume`. Idempotent; mirrors the pattern in `commands/rename.rs`.
/// Rooted at the scratch folder's filesystem root (`/`, or its drive on Windows), as the
/// real `root` volume is.
fn ensure_root_volume() {
    use crate::volume_registry::get_volume_manager;
    use cmdr_local::LocalVolume;
    let scratch = cmdr_fs::testing::scratch_root();
    let fs_root = scratch.ancestors().last().expect("an absolute path has a root");
    get_volume_manager().register_if_absent(
        &test_volume_id("root"),
        Arc::new(LocalVolume::local_folder(
            "Test root",
            fs_root,
            crate::volume_host::host(),
        )),
    );
}

/// Writes a real zip to `path`. A `name` ending in `/` becomes a directory entry.
fn build_zip(path: &Path, entries: &[(&str, &[u8])]) {
    use zip::write::SimpleFileOptions;
    let file = std::fs::File::create(path).expect("create zip");
    let mut writer = zip::ZipWriter::new(file);
    let opts = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for (name, content) in entries {
        if let Some(dir) = name.strip_suffix('/') {
            writer.add_directory(dir, opts).expect("add dir");
        } else {
            writer.start_file(*name, opts).expect("start file");
            writer.write_all(content).expect("write entry");
        }
    }
    writer.finish().expect("finish zip");
}

#[test]
fn orphan_predicate_matches_only_our_subdirs() {
    assert!(is_orphan_temp_name(".cmdr-viewer-abc123"));
    // A sibling name, a plain file, and the write-ops temp family must NOT match.
    assert!(!is_orphan_temp_name("notes.txt"));
    assert!(!is_orphan_temp_name(".cmdr-tmp-abc"));
    assert!(!is_orphan_temp_name("cmdr-viewer-no-dot"));
}

#[test]
fn reaper_removes_only_matching_subdirs() {
    let dir = tempfile::tempdir().expect("tempdir");
    let ours = dir.path().join(".cmdr-viewer-123");
    std::fs::create_dir_all(ours.join("inner")).expect("mk ours");
    std::fs::write(ours.join("inner/f"), b"x").expect("seed");
    let theirs = dir.path().join("keepme");
    std::fs::create_dir_all(&theirs).expect("mk theirs");

    reap_orphan_temps(dir.path());

    assert!(!ours.exists(), "orphan .cmdr-viewer-* subdir should be reaped");
    assert!(theirs.exists(), "unrelated dir must be left alone");
}

#[test]
fn non_archive_path_returns_none() {
    ensure_root_volume();
    let dir = tempfile::tempdir().expect("tempdir");
    let plain = dir.path().join("plain.txt");
    std::fs::write(&plain, b"hi").expect("seed");
    let extract = tempfile::tempdir().expect("extract dir");

    let got = extract_if_routed_with(
        &app_path_of_native(&plain),
        &test_volume_id("root"),
        extract.path(),
        PREVIEW_CAP_BYTES,
    )
    .expect("resolve");
    assert!(got.is_none(), "a non-archive path must not extract");
}

#[test]
fn the_zip_file_itself_returns_none_so_it_views_as_raw_bytes() {
    ensure_root_volume();
    let src = tempfile::tempdir().expect("src dir");
    let zip = src.path().join("bundle.zip");
    build_zip(&zip, &[("inner.txt", b"hello")]);
    let extract = tempfile::tempdir().expect("extract dir");

    // The `.zip` FILE itself is NOT temp-extracted — it views as raw bytes like any
    // binary file. (Extracting inner "" would address the archive ROOT, a directory,
    // and error — so pre-fix this would panic here.)
    let got = extract_if_routed_with(
        &app_path_of_native(&zip),
        &test_volume_id("root"),
        extract.path(),
        PREVIEW_CAP_BYTES,
    )
    .expect("resolve the .zip file");
    assert!(got.is_none(), "the .zip file itself must not extract (raw-bytes view)");

    // A path INSIDE the archive DOES extract to a temp.
    let inner = zip.join("inner.txt");
    let extracted = extract_if_routed_with(
        &app_path_of_native(&inner),
        &test_volume_id("root"),
        extract.path(),
        PREVIEW_CAP_BYTES,
    )
    .expect("resolve inner entry");
    assert!(extracted.is_some(), "an inner path extracts to a temp");
}

#[test]
fn refuses_oversize_entry_before_extracting() {
    ensure_root_volume();
    let extract = tempfile::tempdir().expect("extract dir");
    let src = tempfile::tempdir().expect("src dir");
    let zip = src.path().join("big.zip");
    // 200 KiB: bigger than one 128 KiB decompression chunk, so the reported `size`
    // pins the refusal to the up-front declared-size guard (the full 204,800 bytes from
    // the index) rather than the streaming byte-cap backstop, which could only ever
    // report a chunk-bounded count. That makes "refuse BEFORE extraction" an observable
    // contract, not just "refuse eventually".
    let entry_len = 200 * 1024;
    build_zip(&zip, &[("data.bin", &vec![0u8; entry_len])]);

    let inner = zip.join("data.bin");
    let err = extract_if_routed_with(&app_path_of_native(&inner), &test_volume_id("root"), extract.path(), 10)
        .expect_err("oversize must be refused");
    assert!(
        matches!(err, ViewerError::TooLargeToPreview { size, cap: 10 } if size == entry_len as u64),
        "expected TooLargeToPreview with the full declared size (refused before extraction), got {err:?}"
    );

    // Refused from the index's declared size, BEFORE any temp subdir was created.
    let created: Vec<_> = cmdr_fs::dir_read::read_dir(extract.path())
        .expect("read extract dir")
        .flatten()
        .collect();
    assert!(
        created.is_empty(),
        "no temp should exist after a cap refusal, found {created:?}"
    );
}

#[test]
fn directory_entry_in_zip_is_rejected() {
    ensure_root_volume();
    let extract = tempfile::tempdir().expect("extract dir");
    let src = tempfile::tempdir().expect("src dir");
    let zip = src.path().join("d.zip");
    build_zip(&zip, &[("sub/", b""), ("sub/f.txt", b"x")]);

    let inner = zip.join("sub");
    let err = extract_if_routed_with(
        &app_path_of_native(&inner),
        &test_volume_id("root"),
        extract.path(),
        PREVIEW_CAP_BYTES,
    )
    .expect_err("a directory entry can't be previewed");
    assert!(
        matches!(err, ViewerError::IsDirectory),
        "expected IsDirectory, got {err:?}"
    );
}

#[test]
fn text_file_in_zip_round_trips_and_its_temp_goes_after_close() {
    let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    ensure_root_volume();
    let extract = tempfile::tempdir().expect("extract dir");
    init_materialize_dir(extract.path().to_path_buf());

    let src = tempfile::tempdir().expect("src dir");
    let zip = src.path().join("bundle.zip");
    let content = b"line one\nline two\n";
    build_zip(&zip, &[("notes.txt", content)]);

    let inner = zip.join("notes.txt");
    let result = viewer()
        .open_session(&app_path_of_native(&inner), &root_volume_id())
        .expect("open preview");

    // The viewer shows the entry's basename, not the uuid temp name.
    assert_eq!(result.file_name, "notes.txt");

    // Exactly one `.cmdr-viewer-*` subdir under the reaper-covered extract dir, and its
    // extracted file's bytes match the original entry (round-trip).
    let subdirs: Vec<_> = cmdr_fs::dir_read::read_dir(extract.path())
        .expect("read extract dir")
        .flatten()
        .collect();
    assert_eq!(subdirs.len(), 1, "one temp subdir expected, found {subdirs:?}");
    let subdir_name = subdirs[0].file_name();
    assert!(
        is_orphan_temp_name(&subdir_name.to_string_lossy()),
        "temp subdir must match the reaper glob: {subdir_name:?}"
    );
    let temp_file = subdirs[0].path().join("notes.txt");
    assert_eq!(
        std::fs::read(&temp_file).expect("read temp"),
        content,
        "extracted bytes must match"
    );

    // Closing the session (both close paths funnel here) keeps the copy two minutes for the
    // next open, then it goes.
    viewer().close_session(&result.session_id).expect("close");
    assert_kept_then_gone(extract.path());
}

#[test]
fn image_in_zip_opens_as_media_and_its_temp_goes_after_close() {
    let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    ensure_root_volume();
    let extract = tempfile::tempdir().expect("extract dir");
    init_materialize_dir(extract.path().to_path_buf());

    let src = tempfile::tempdir().expect("src dir");
    let zip = src.path().join("pics.zip");
    // A PNG signature is enough for magic-byte classification as an image.
    let png = b"\x89PNG\r\n\x1a\n and the rest doesn't matter for classification";
    build_zip(&zip, &[("logo.png", png)]);

    let inner = zip.join("logo.png");
    let result = viewer()
        .open_session(&app_path_of_native(&inner), &root_volume_id())
        .expect("open image preview");

    // The extracted image renders inline (media session): a media token, right title.
    assert!(
        matches!(result.kind, super::ViewerContentKind::Image),
        "expected Image, got {:?}",
        result.kind
    );
    assert!(
        result.media_token.is_some(),
        "an image preview must mint a cmdr-media:// token"
    );
    assert_eq!(result.file_name, "logo.png");

    // The media session inherited the lease: closing it starts the copy's two minutes.
    viewer().close_session(&result.session_id).expect("close");
    assert_kept_then_gone(extract.path());
}

/// Registers a volume whose paths the OS can't open (standing in for a phone over
/// ADB or MTP, or an SFTP / WebDAV server) under `id`, holding one `notes.txt`, and
/// returns that file's app path. `InMemoryVolume` answers `paths_are_os_visible()`
/// `false` by default; the assert keeps the fixture honest about it.
fn a_volume_the_os_cant_open(id: &str, content: &[u8]) -> String {
    use crate::file_system::volume::{InMemoryVolume, Volume as _};
    use crate::volume_registry::get_volume_manager;

    let root = format!("mtp://{id}/1");
    let volume = InMemoryVolume::new("Phone").with_root(&root);
    let path = format!("{root}/notes.txt");
    tauri::async_runtime::block_on(
        volume.create_file(AppPath::from_normalized(&path).expect("a canonical app path"), content),
    )
    .expect("seed the file");
    assert!(
        !volume.paths_are_os_visible(),
        "the fixture must model a volume the OS can't open"
    );
    get_volume_manager().register(&test_volume_id(id), Arc::new(volume));
    path
}

/// A file on a volume whose paths the OS can't open is pulled through the volume
/// into the same bounded temp a routed entry uses, read from there, and the temp goes
/// on close. Pre-fix the open went straight to `std::fs`, found nothing at `mtp://…`,
/// and answered `NotFound` (F3 on a real phone over ADB did exactly that).
#[test]
fn a_file_on_a_volume_the_os_cant_open_is_pulled_into_a_temp_and_its_lines_read() {
    let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let extract = crate::test_support::TestDir::new("viewer_pull");
    init_materialize_dir(extract.to_path_buf());
    let path = a_volume_the_os_cant_open("viewer-pull-cell", b"first line\nsecond line\n");

    let opened = viewer()
        .open_session(&app_path_of_wire(&path), &test_volume_id("viewer-pull-cell"))
        .expect("the file opens");
    assert_eq!(opened.file_name, "notes.txt");
    assert_eq!(opened.initial_lines.rows[0].text, "first line");
    assert_eq!(opened.initial_lines.rows[1].text, "second line");
    let subdirs: Vec<_> = cmdr_fs::dir_read::read_dir(&extract)
        .expect("read extract dir")
        .flatten()
        .collect();
    assert_eq!(subdirs.len(), 1, "one temp subdir expected, found {subdirs:?}");

    viewer().close_session(&opened.session_id).expect("close");
    assert_kept_then_gone(&extract);
}

/// A file past the cap on such a volume answers the typed `TooLargeToPreview` the
/// frontend words ("too big to preview from here"), from the size the volume reports,
/// before a temp exists. 100 KiB is past one 64 KiB in-memory chunk, so the reported
/// `size` pins the refusal to the up-front guard rather than the streaming backstop.
/// Pre-fix nothing was pulled, so there was no refusal to give.
#[test]
fn a_file_past_the_cap_on_a_volume_the_os_cant_open_is_refused_before_a_temp_exists() {
    let extract = crate::test_support::TestDir::new("viewer_pull_cap");
    let entry_len = 100 * 1024;
    let path = a_volume_the_os_cant_open("viewer-pull-cap-cell", &vec![b'x'; entry_len]);

    let outcome = materialize_for_viewer_with(
        &app_path_of_wire(&path),
        &test_volume_id("viewer-pull-cap-cell"),
        &extract,
        10,
        &super::PendingOpen::new(),
    );
    assert!(
        matches!(outcome, Err(ViewerError::TooLargeToPreview { size, cap: 10 }) if size == entry_len as u64),
        "expected TooLargeToPreview with the declared size, got {outcome:?}"
    );
    let created: Vec<_> = cmdr_fs::dir_read::read_dir(&extract)
        .expect("read extract dir")
        .flatten()
        .collect();
    assert!(created.is_empty(), "no temp after a cap refusal, found {created:?}");
}

/// A phone that sends a file slowly: chunks arrive `CHUNK_DELAY` apart, and the
/// volume counts what a pull asked of it, so a test can tell "the pull stopped
/// reading" from "the pull read everything and threw it away".
struct SlowPhone {
    inner: crate::file_system::volume::InMemoryVolume,
    chunks_served: Arc<AtomicUsize>,
    stream_dropped: Arc<AtomicBool>,
    /// Set for one that checks before it reads.
    check_may_end: Option<Arc<AtomicBool>>,
}

/// 64 KiB, `InMemoryVolume`'s chunk size.
const PHONE_CHUNK: usize = 64 * 1024;
/// Sixteen chunks at 25 ms each: long enough to close the window mid-pull.
const PHONE_FILE_LEN: usize = 16 * PHONE_CHUNK;
const CHUNK_DELAY: std::time::Duration = std::time::Duration::from_millis(25);

struct CountingStream {
    inner: Box<dyn crate::file_system::volume::VolumeReadStream>,
    chunks_served: Arc<AtomicUsize>,
    stream_dropped: Arc<AtomicBool>,
}

impl Drop for CountingStream {
    fn drop(&mut self) {
        self.stream_dropped.store(true, Ordering::SeqCst);
    }
}

impl crate::file_system::volume::VolumeReadStream for CountingStream {
    fn next_chunk(
        &mut self,
    ) -> std::pin::Pin<Box<dyn Future<Output = Option<Result<Vec<u8>, VolumeError>>> + Send + '_>> {
        Box::pin(async move {
            let chunk = self.inner.next_chunk().await;
            if matches!(chunk, Some(Ok(_))) {
                self.chunks_served.fetch_add(1, Ordering::SeqCst);
            }
            chunk
        })
    }

    fn total_size(&self) -> crate::file_system::volume::StreamLength {
        self.inner.total_size()
    }

    fn bytes_read(&self) -> u64 {
        self.inner.bytes_read()
    }

    fn modified_at(&self) -> Option<std::time::SystemTime> {
        self.inner.modified_at()
    }

    /// The source's own metadata, so a destination that stores it keeps it.
    fn metadata(&self, wanted: cmdr_fs::metadata::MetadataClasses) -> cmdr_fs::metadata::CarriedMetadata {
        self.inner.metadata(wanted)
    }
}

impl crate::file_system::volume::Volume for SlowPhone {
    cmdr_fs::plain_volume_answers!(plain =>
        delete_directory, resolved_path, backend_kind, links_land_last, listings_end_early, node_identity,
        reached_node, supports_local_fs_access, tells_links_apart, undecided_folder, unlisted_files,
        create_directory_errors_on_existing_dir, flush_writes, unknown_length_files,
    );
    fn name(&self) -> &str {
        self.inner.name()
    }

    fn root(&self) -> &AppPath {
        self.inner.root()
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn list_directory<'a>(
        &'a self,
        path: &'a AppPath,
        on_progress: Option<&'a (dyn Fn(crate::file_system::volume::ListingProgress) + Sync)>,
    ) -> std::pin::Pin<Box<dyn Future<Output = Result<Vec<cmdr_fs::entry::FileEntry>, VolumeError>> + Send + 'a>> {
        self.inner.list_directory(path, on_progress)
    }

    fn get_metadata<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> std::pin::Pin<Box<dyn Future<Output = Result<cmdr_fs::entry::FileEntry, VolumeError>> + Send + 'a>> {
        self.inner.get_metadata(path)
    }

    fn paths_are_os_visible(&self) -> bool {
        false
    }

    fn check_before_copying_out<'a>(
        &'a self,
        on_progress: &'a (dyn Fn(cmdr_fs::volume::SourceCheckProgress) + Sync),
    ) -> cmdr_fs::volume::Answering<'a, Result<(), VolumeError>> {
        Box::pin(async move {
            let Some(may_end) = &self.check_may_end else {
                return Ok(());
            };
            on_progress(cmdr_fs::volume::SourceCheckProgress {
                done_bytes: 30,
                total_bytes: 100,
            });
            while !may_end.load(Ordering::SeqCst) {
                tokio::task::yield_now().await;
            }
            Ok(())
        })
    }

    fn open_read_stream<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> std::pin::Pin<
        Box<
            dyn Future<Output = Result<Box<dyn crate::file_system::volume::VolumeReadStream>, VolumeError>> + Send + 'a,
        >,
    > {
        Box::pin(async move {
            let inner = self.inner.open_read_stream(path).await?;
            Ok(Box::new(CountingStream {
                inner,
                chunks_served: Arc::clone(&self.chunks_served),
                stream_dropped: Arc::clone(&self.stream_dropped),
            }) as Box<dyn crate::file_system::volume::VolumeReadStream>)
        })
    }
}

/// Registers a [`SlowPhone`] under `id` holding one `PHONE_FILE_LEN`-byte `big.log`,
/// and returns that file's path with the phone's two counters.
fn a_slow_phone(id: &str) -> (String, Arc<AtomicUsize>, Arc<AtomicBool>) {
    a_slow_phone_that_checks(id, None)
}

/// [`a_slow_phone`] with a check before its first read, as a disk image has, which goes on until
/// `check_may_end` flips.
fn a_slow_phone_that_checks(
    id: &str,
    check_may_end: Option<Arc<AtomicBool>>,
) -> (String, Arc<AtomicUsize>, Arc<AtomicBool>) {
    use crate::file_system::volume::{InMemoryVolume, Volume as _};
    use crate::volume_registry::get_volume_manager;

    let root = format!("mtp://{id}/1");
    let inner = InMemoryVolume::new("Phone")
        .with_root(&root)
        .with_read_chunk_delay(CHUNK_DELAY);
    let path = format!("{root}/big.log");
    tauri::async_runtime::block_on(inner.create_file(
        AppPath::from_normalized(&path).expect("a canonical app path"),
        &vec![b'x'; PHONE_FILE_LEN],
    ))
    .expect("seed the file");
    let chunks_served = Arc::new(AtomicUsize::new(0));
    let stream_dropped = Arc::new(AtomicBool::new(false));
    get_volume_manager().register(
        &test_volume_id(id),
        Arc::new(SlowPhone {
            inner,
            chunks_served: Arc::clone(&chunks_served),
            stream_dropped: Arc::clone(&stream_dropped),
            check_may_end,
        }),
    );
    (path, chunks_served, stream_dropped)
}

/// `inspect_file` has a five-second per-path budget. Once its flag flips, a remote
/// pull stops at the next chunk boundary, drops the source stream, and removes its
/// partial temp instead of continuing on a detached blocking thread.
#[test]
fn an_inspection_cancel_stops_the_pull_and_removes_its_partial_temp() {
    let extract = crate::test_support::TestDir::new("inspect_pull_cancel");
    let (path, chunks_served, stream_dropped) = a_slow_phone("inspect-pull-cancel-cell");
    let cancel = Arc::new(AtomicBool::new(false));

    let puller = {
        let cancel = Arc::clone(&cancel);
        let dir = extract.to_path_buf();
        std::thread::spawn(move || {
            materialize_cancellable_in(
                &app_path_of_wire(&path),
                &test_volume_id("inspect-pull-cancel-cell"),
                &dir,
                EXTRACT_CAP_FOR_TESTS,
                &super::PendingOpen::new(),
                &cancel,
            )
        })
    };
    crate::test_support::wait_until(
        std::time::Duration::from_secs(5),
        "the inspection pull to read its first chunks",
        || chunks_served.load(Ordering::SeqCst) >= 2,
    );

    cancel.store(true, Ordering::Relaxed);
    let outcome = puller.join().expect("the puller thread");

    assert!(
        matches!(outcome, Err(ViewerError::Cancelled)),
        "a cancelled inspection answers Cancelled, got {outcome:?}"
    );
    let served = chunks_served.load(Ordering::SeqCst);
    assert!(
        served < PHONE_FILE_LEN / PHONE_CHUNK,
        "the cancelled inspection must stop reading; it read {served} of 16 chunks"
    );
    assert!(
        stream_dropped.load(Ordering::SeqCst),
        "the stream is dropped, so no further chunk can be read"
    );
    assert!(temps_in(&extract).is_empty(), "the partial temp must be removed");
}

/// A file of a crafted archive: its decoder hands out one chunk, then works on and on
/// without another. Whoever asked for it gives up at that moment.
struct QuietMember {
    given_up: Arc<AtomicBool>,
    read: u64,
    dropped: Arc<AtomicBool>,
}

impl Drop for QuietMember {
    fn drop(&mut self) {
        self.dropped.store(true, Ordering::SeqCst);
    }
}

impl crate::file_system::volume::VolumeReadStream for QuietMember {
    fn next_chunk(
        &mut self,
    ) -> std::pin::Pin<Box<dyn Future<Output = Option<Result<Vec<u8>, VolumeError>>> + Send + '_>> {
        Box::pin(async move {
            if self.read > 0 {
                self.given_up.store(true, Ordering::SeqCst);
                std::future::pending::<()>().await;
            }
            self.read = 4;
            Some(Ok(b"text".to_vec()))
        })
    }

    fn total_size(&self) -> crate::file_system::volume::StreamLength {
        crate::file_system::volume::StreamLength::Known(1000)
    }

    fn bytes_read(&self) -> u64 {
        self.read
    }

    fn modified_at(&self) -> Option<std::time::SystemTime> {
        None
    }
}

/// Giving up on a file in an archive stops the wait for its next chunk too, or a crafted
/// one would keep its decoder, a thread, and all their memory for hours after. It hangs
/// (and the test runner's time limit fails it) if the pull only looks between chunks.
#[test]
fn giving_up_on_a_quiet_archive_stops_its_decoder_and_leaves_no_temp() {
    let dir = crate::test_support::TestDir::new("viewer_pull_quiet");
    let (given_up, dropped) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
    let stream = Box::new(QuietMember {
        given_up: Arc::clone(&given_up),
        read: 0,
        dropped: Arc::clone(&dropped),
    });
    let member = StreamedMember {
        entry_path: &app_path_of_wire("/bundle.rar/notes.txt"),
        name: "notes.txt",
        size: 1000,
    };
    let pull = stream_member_to_temp_in(stream, member, &dir, PREVIEW_CAP_BYTES, &given_up);
    let outcome = tauri::async_runtime::block_on(pull);

    assert!(matches!(outcome, Err(ViewerError::Cancelled)), "{outcome:?}");
    assert!(
        dropped.load(Ordering::SeqCst),
        "the stream is dropped, which stops the decoder"
    );
    let left = cmdr_fs::dir_read::read_dir(&dir).expect("read the temp dir").count();
    assert_eq!(left, 0, "no temp");
}

/// Closing the viewer window mid-pull stops the pull at the source: it reads no
/// further chunks, drops the stream (which cancels a network backend's producer),
/// deletes the partial temp, and the open answers `Cancelled`. Pre-fix the pull ran
/// to the end of the file, and its temp lived until the session closed or the app quit.
#[test]
fn closing_the_window_mid_pull_stops_reading_and_leaves_no_temp() {
    let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let extract = crate::test_support::TestDir::new("viewer_pull_close");
    init_materialize_dir(extract.to_path_buf());
    let (path, chunks_served, stream_dropped) = a_slow_phone("viewer-close-mid-pull-cell");
    let window = "viewer-close-mid-pull";

    let open = viewer().begin_pending_open(window);
    let opener = {
        let open = Arc::clone(&open);
        std::thread::spawn(move || {
            viewer().open_for_window(
                &app_path_of_wire(&path),
                &test_volume_id("viewer-close-mid-pull-cell"),
                window,
                false,
                super::RowText::Raw,
                &open,
            )
        })
    };
    crate::test_support::wait_until(
        std::time::Duration::from_secs(5),
        "the pull to read its first chunks",
        || chunks_served.load(Ordering::SeqCst) >= 2,
    );

    viewer().close_session_for_window(window);
    let outcome = opener.join().expect("the opener thread");
    viewer().end_pending_open(window, &open);

    assert!(
        matches!(outcome, Err(ViewerError::Cancelled)),
        "a closed window's open answers Cancelled, got {outcome:?}"
    );
    let served = chunks_served.load(Ordering::SeqCst);
    assert!(
        served < PHONE_FILE_LEN / PHONE_CHUNK,
        "the pull must stop reading when the window closes; it read {served} of 16 chunks"
    );
    assert!(
        stream_dropped.load(Ordering::SeqCst),
        "the stream is dropped, so no further chunk can be read"
    );
    let left: Vec<_> = cmdr_fs::dir_read::read_dir(&extract)
        .expect("read extract dir")
        .flatten()
        .collect();
    assert!(left.is_empty(), "the partial temp goes with the pull, found {left:?}");
}

/// While it pulls, an open reports bytes against the size the source declared, and
/// ends with all of them. That's what the viewer's progress bar draws from.
#[test]
fn a_pull_reports_its_progress_against_the_declared_size() {
    let extract = crate::test_support::TestDir::new("viewer_pull_progress");
    let (path, _, _) = a_slow_phone("viewer-pull-progress-cell");
    let open = Arc::new(super::PendingOpen::new());

    let puller = {
        let open = Arc::clone(&open);
        let dir = extract.to_path_buf();
        std::thread::spawn(move || {
            materialize_for_viewer_with(
                &app_path_of_wire(&path),
                &test_volume_id("viewer-pull-progress-cell"),
                &dir,
                EXTRACT_CAP_FOR_TESTS,
                &open,
            )
        })
    };
    crate::test_support::wait_until(
        std::time::Duration::from_secs(5),
        "the pull to report a first chunk",
        || open.pull_progress().is_some_and(|p| p.bytes_done > 0),
    );
    let midway = open.pull_progress().expect("progress mid-pull");
    assert_eq!(midway.bytes_total, Some(PHONE_FILE_LEN as u64));
    assert!(midway.bytes_done <= PHONE_FILE_LEN as u64);

    puller
        .join()
        .expect("the puller thread")
        .expect("the pull finishes")
        .expect("a temp");
    assert_eq!(
        open.pull_progress(),
        Some(super::PullProgress {
            bytes_done: PHONE_FILE_LEN as u64,
            bytes_total: Some(PHONE_FILE_LEN as u64),
            is_check: false,
        })
    );
}

/// A small file in a big disk image waits until the whole image is checked. The window hears
/// how far that is, or it would say nothing for a minute and then that the file stopped arriving.
#[test]
fn a_pull_reports_the_check_that_comes_before_it() {
    let extract = crate::test_support::TestDir::new("viewer_pull_check");
    let check_may_end = Arc::new(AtomicBool::new(false));
    let path = a_slow_phone_that_checks("viewer-pull-check-cell", Some(Arc::clone(&check_may_end))).0;
    let open = Arc::new(super::PendingOpen::new());

    let puller = {
        let open = Arc::clone(&open);
        let dir = extract.to_path_buf();
        std::thread::spawn(move || {
            materialize_for_viewer_with(
                &app_path_of_wire(&path),
                &test_volume_id("viewer-pull-check-cell"),
                &dir,
                EXTRACT_CAP_FOR_TESTS,
                &open,
            )
        })
    };
    crate::test_support::wait_until(std::time::Duration::from_secs(5), "the check to report", || {
        open.pull_progress().is_some()
    });
    assert_eq!(
        open.pull_progress(),
        Some(super::PullProgress {
            bytes_done: 30,
            bytes_total: Some(100),
            is_check: true,
        })
    );
    check_may_end.store(true, Ordering::SeqCst);

    puller
        .join()
        .expect("the puller thread")
        .expect("the pull finishes")
        .expect("a temp");
    assert!(open.pull_progress().is_some_and(|progress| !progress.is_check));
}

const EXTRACT_CAP_FOR_TESTS: u64 = PREVIEW_CAP_BYTES;

/// The temp subdirs left in `dir`.
fn temps_in(dir: &Path) -> Vec<cmdr_fs::dir_read::DirEntry> {
    cmdr_fs::dir_read::read_dir(dir)
        .expect("read extract dir")
        .flatten()
        .collect()
}

/// A closed session's copy stays in the kept copies (`copy_cache.rs`) for the next open,
/// then goes once its two minutes run out.
fn assert_kept_then_gone(dir: &Path) {
    let kept = temps_in(dir);
    assert_eq!(kept.len(), 1, "one copy kept for the next open, found {kept:?}");
    super::copy_cache::COPIES.run_out_the_clock();
    let left = temps_in(dir);
    assert!(left.is_empty(), "the copy goes once its time runs out, found {left:?}");
}

/// Switching an open file's view ("View as text", or back to the image) reopens it
/// for the same window. When that window's session already holds a temp copy of the
/// file, the new session shares it: the switch reads nothing from the phone, and the
/// temp's two minutes start only once the last session using it closes. Pre-fix every
/// switch pulled the whole file again.
#[test]
fn switching_the_view_mode_reuses_the_windows_temp_and_reads_nothing_from_the_phone() {
    let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let extract = crate::test_support::TestDir::new("viewer_mode_switch");
    init_materialize_dir(extract.to_path_buf());
    let (path, chunks_served, _) = a_slow_phone("viewer-mode-switch-cell");
    let window = "viewer-mode-switch";

    let first = viewer()
        .open_for_window(
            &app_path_of_wire(&path),
            &test_volume_id("viewer-mode-switch-cell"),
            window,
            false,
            super::RowText::Raw,
            &super::PendingOpen::new(),
        )
        .expect("the first open");
    let after_first = chunks_served.load(Ordering::SeqCst);
    assert_eq!(
        after_first,
        PHONE_FILE_LEN / PHONE_CHUNK,
        "the first open pulls the whole file"
    );

    let second = viewer()
        .open_for_window(
            &app_path_of_wire(&path),
            &test_volume_id("viewer-mode-switch-cell"),
            window,
            true,
            super::RowText::Raw,
            &super::PendingOpen::new(),
        )
        .expect("the view-as-text open");
    assert_eq!(
        chunks_served.load(Ordering::SeqCst),
        after_first,
        "the mode switch reads zero bytes from the phone"
    );

    // The frontend closes the old session once it has swapped to the new one.
    viewer()
        .close_session(&first.session_id)
        .expect("close the first session");
    let lines = viewer()
        .get_lines(
            &second.session_id,
            super::SeekTarget::Row(0),
            1,
            &AtomicBool::new(false),
        )
        .expect("the new session still reads its file");
    assert!(lines.texts()[0].starts_with('x'));
    let temps = temps_in(&extract);
    assert_eq!(temps.len(), 1, "one temp, shared rather than copied, found {temps:?}");

    assert_eq!(
        super::copy_cache::COPIES.next_deadline(),
        None,
        "no countdown while a session still holds it"
    );

    viewer()
        .close_session(&second.session_id)
        .expect("close the second session");
    assert_kept_then_gone(&extract);
}

/// A second viewer window on the same file opens the copy the first one holds (the kept
/// copies, `copy_cache.rs`), and closing one window never takes the file out from under
/// the other.
#[test]
fn another_window_on_the_same_file_shares_the_kept_copy() {
    let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let extract = crate::test_support::TestDir::new("viewer_two_windows");
    init_materialize_dir(extract.to_path_buf());
    let (path, chunks_served, _) = a_slow_phone("viewer-two-windows-cell");

    let first = viewer()
        .open_for_window(
            &app_path_of_wire(&path),
            &test_volume_id("viewer-two-windows-cell"),
            "viewer-window-one",
            false,
            super::RowText::Raw,
            &super::PendingOpen::new(),
        )
        .expect("the first window's open");
    let after_first = chunks_served.load(Ordering::SeqCst);
    let second = viewer()
        .open_for_window(
            &app_path_of_wire(&path),
            &test_volume_id("viewer-two-windows-cell"),
            "viewer-window-two",
            false,
            super::RowText::Raw,
            &super::PendingOpen::new(),
        )
        .expect("the second window's open");
    assert_eq!(
        chunks_served.load(Ordering::SeqCst),
        after_first,
        "a second window reads nothing from the phone"
    );

    viewer()
        .close_session(&first.session_id)
        .expect("close the first window's session");
    viewer()
        .get_lines(
            &second.session_id,
            super::SeekTarget::Row(0),
            1,
            &AtomicBool::new(false),
        )
        .expect("the second window still reads");
    viewer()
        .close_session(&second.session_id)
        .expect("close the second window's session");
    assert_kept_then_gone(&extract);
}

/// The cap fires for a `.zip` entry AND for a blob in a repo's virtual `.git`
/// snapshot, so its log line names no namespace. Pinned because "from the archive"
/// read as a plain lie once the git portal started routing through here.
#[test]
fn the_too_large_display_string_names_no_particular_routed_source() {
    let rendered = ViewerError::TooLargeToPreview { size: 9, cap: 2 }.to_string();
    assert_eq!(
        rendered,
        "This item is too large to preview from here (size 9, limit 2)"
    );
}

fn at(path: &str) -> &AppPath {
    AppPath::from_normalized(path).expect("a canonical app path")
}

#[test]
fn an_archived_file_says_so_whatever_route_it_came_through() {
    // An S3 object in Glacier, opened directly or as the zip a route reads
    // through: either way the fix is a restore, so the viewer names it rather
    // than offering the generic read failure's Retry.
    for routed in [None, Some(RoutedKind::Archive)] {
        assert!(
            matches!(
                map_volume_error(VolumeError::ColdStorage("/b/old.zip".into()), routed, at("/b/old.zip")),
                ViewerError::ColdStorage
            ),
            "routed: {routed:?}"
        );
    }
}

#[test]
fn a_file_in_use_says_so_whatever_route_it_came_through() {
    // A PDF someone has open on an SMB share (cmdr-reports#110), opened directly or as
    // the zip a route reads through: either way the fix is closing it there, so the
    // viewer names it rather than the generic "couldn't read".
    for routed in [None, Some(RoutedKind::Archive)] {
        assert!(
            matches!(
                map_volume_error(
                    VolumeError::FileInUse("/Volumes/share/report.pdf".into()),
                    routed,
                    at("/Volumes/share/report.pdf")
                ),
                ViewerError::FileInUse
            ),
            "routed: {routed:?}"
        );
    }
}

#[test]
fn a_dead_link_target_says_so_rather_than_a_bare_read_failure() {
    assert!(matches!(
        map_volume_error(
            VolumeError::LinkTargetUnreachable("/smb/nas/data/a.jpg".into()),
            None,
            at("/smb/nas/data/a.jpg")
        ),
        ViewerError::LinkTargetUnreachable
    ));
    assert!(matches!(
        map_volume_error(
            VolumeError::LinkNeedsConsent(Box::new(cmdr_fs::volume::LinkSignIn {
                path: "/smb/nas/data/a.jpg".into(),
                server: "nas".into(),
                target: "fs01".into(),
            })),
            None,
            at("/smb/nas/data/a.jpg")
        ),
        ViewerError::LinkNeedsConsent
    ));
}

/// A refusal the viewer has no twin for keeps the volume error typed, so a log line marks the
/// path it names; its plain text, the technical details, stays the volume error's own words.
#[test]
fn a_read_failure_marks_the_path_its_volume_error_names() {
    use cmdr_fs::log_error::LogError;
    use cmdr_fs::log_private::LogPrivate;

    let path = "Trips/Summer (Lake House) 2026/IMG 0001.jpg";
    let span = LogPrivate::path(path).to_string();
    for routed in [None, Some(RoutedKind::Archive), Some(RoutedKind::GitPortal)] {
        let cause = VolumeError::DeletePending(path.to_string());
        let error = map_volume_error(cause.clone(), routed, at("/Trips/a.jpg"));
        let logged = LogError(&error).to_string();
        assert!(logged.contains(&span), "routed: {routed:?}: {logged:?}");
        assert_eq!(error.to_string(), cause.to_string(), "routed: {routed:?}");
    }
}

/// Hands `password` to the archive `path` leads into, the way the viewer window's unlock
/// prompt does: through the `unlock_container` command, which stores it on the archive's
/// `ArchiveVolume` unchecked (the retried open proves it).
fn unlock_archive_at(path: &str, password: &str) {
    use crate::commands::file_system::unlock_container;
    use crate::file_system::volume::UnlockOutcome;

    let runtime = tokio::runtime::Runtime::new().expect("a runtime");
    let outcome = runtime
        .block_on(unlock_container(
            "root".to_string(),
            path.to_string(),
            password.to_string(),
            false,
            uuid::Uuid::new_v4().to_string(),
        ))
        .expect("the archive takes the password");
    assert!(matches!(outcome, UnlockOutcome::Stored), "got {outcome:?}");
}

/// The viewer half of opening an encrypted entry in a browsed zip: no password yet reads
/// as `NeedsPassword` (the window prompts on it), a wrong one as `NeedsPassword` with
/// `wrong_attempt` (the prompt says "That didn't work"), and the right one opens it.
/// ❌ Never the generic archive failure: that left a double-click doing nothing useful.
fn assert_locked_entry_prompts_then_opens(zip_bytes: Vec<u8>, archive_name: &str, password: &str, content: &[u8]) {
    use cmdr_fs::volume::LockedContainer;

    let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    ensure_root_volume();
    let extract = tempfile::tempdir().expect("extract dir");
    init_materialize_dir(extract.path().to_path_buf());

    let src = tempfile::tempdir().expect("src dir");
    let zip = src.path().join(archive_name);
    std::fs::write(&zip, zip_bytes).expect("write the locked zip");
    let inner = app_path_of_native(&zip.join("secret.txt"));

    let first = viewer()
        .open_session(&inner, &root_volume_id())
        .expect_err("no password yet");
    assert!(
        matches!(
            first,
            ViewerError::NeedsPassword {
                container: LockedContainer::Archive,
                wrong_attempt: false
            }
        ),
        "got {first:?}"
    );

    unlock_archive_at(&inner.wire(), "not the password");
    let wrong = viewer()
        .open_session(&inner, &root_volume_id())
        .expect_err("a wrong password");
    assert!(
        matches!(
            wrong,
            ViewerError::NeedsPassword {
                container: LockedContainer::Archive,
                wrong_attempt: true
            }
        ),
        "got {wrong:?}"
    );
    assert!(temps_in(extract.path()).is_empty(), "a refused pull leaves no temp");

    unlock_archive_at(&inner.wire(), password);
    let opened = viewer()
        .open_session(&inner, &root_volume_id())
        .expect("the right password opens it");
    assert_eq!(opened.file_name, "secret.txt");
    let temps = temps_in(extract.path());
    assert_eq!(temps.len(), 1, "one temp subdir expected, found {temps:?}");
    assert_eq!(
        std::fs::read(temps[0].path().join("secret.txt")).expect("read temp"),
        content,
        "the temp holds the decrypted bytes"
    );
    viewer().close_session(&opened.session_id).expect("close");
}

#[test]
fn an_aes_zip_entry_asks_for_its_password_and_opens_once_given() {
    use cmdr_archive::test_fixtures::{CryptoFixtureFile, build_aes_zip};

    let content = b"the eagle lands at noon\n";
    let bytes = build_aes_zip(
        &[CryptoFixtureFile {
            name: "secret.txt".to_string(),
            content: content.to_vec(),
            encrypted: true,
        }],
        "open sesame",
        zip::AesMode::Aes256,
    );
    assert_locked_entry_prompts_then_opens(bytes, "locked-aes.zip", "open sesame", content);
}

/// ZipCrypto's one-byte check can let a wrong password through to the stream, where the
/// CRC catches it mid-pull: that still reads as a wrong attempt, not a damaged archive.
#[test]
fn a_zipcrypto_entry_asks_for_its_password_and_opens_once_given() {
    use cmdr_archive::test_fixtures::{CryptoFixtureFile, build_zipcrypto_zip};

    let content = b"the eagle lands at noon\n";
    let bytes = build_zipcrypto_zip(
        &[CryptoFixtureFile {
            name: "secret.txt".to_string(),
            content: content.to_vec(),
            encrypted: true,
        }],
        "open sesame",
    );
    assert_locked_entry_prompts_then_opens(bytes, "locked-zipcrypto.zip", "open sesame", content);
}

#[test]
fn a_locked_container_keeps_what_it_is_and_whether_a_password_was_refused_whatever_route() {
    use cmdr_fs::volume::LockedContainer;

    for routed in [
        None,
        Some(RoutedKind::Archive),
        Some(RoutedKind::ArchiveInSnapshot),
        Some(RoutedKind::Restic),
    ] {
        for (container, wrong_attempt) in [
            (LockedContainer::Archive, false),
            (LockedContainer::Archive, true),
            (LockedContainer::ResticRepo, false),
        ] {
            let mapped = map_volume_error(
                VolumeError::NeedsPassword {
                    container,
                    wrong_attempt,
                },
                routed,
                at("/tmp/cmdr-viewer-test/locked.zip/a.txt"),
            );
            assert!(
                matches!(mapped, ViewerError::NeedsPassword { container: c, wrong_attempt: w } if c == container && w == wrong_attempt),
                "routed: {routed:?}, got {mapped:?}"
            );
        }
    }
}
