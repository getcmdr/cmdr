//! What a local name becomes as a zip entry name, on the copy-in and compress routes:
//! its own Unicode text, losslessly, or, for a name with none (a Linux `caf\xE9.txt`), a
//! counted skip that keeps a move's source. ❌ Never a dropped item reported as a success,
//! and never a lossy `caf\u{FFFD}.txt` that can land on a real entry of that name
//! (#1832; `crates/cmdr-fs/DETAILS.md` § "App paths": never lossy past the OS boundary). Why such a name can't be written
//! as its raw bytes: `routing::entry_name_text`.
#![cfg(unix)] // `LocalPosixVolume` / `LocalVolume` sources; the non-UTF-8 cells are Linux-only.

use super::test_support::*;
use crate::types::ArchiveNameRefusal;
use cmdr_archive::{ArchiveFormat, ArchiveVolume};
use cmdr_fs::app_path::AppNameBuf;
use cmdr_fs::volume::InMemoryVolume;
use cmdr_fs::volume::host::VolumeHost;

/// A name holding a literal escape-range code point: valid Unicode text, so a zip holds it
/// as itself. The app spells it through its UTF-8 bytes (four byte escapes), which is what a
/// compress wrote into the zip before #1832.
const LITERAL_NAME: &str = "x\u{10FEE9}.txt";

async fn copy_into(
    engine: &TestOperations,
    archive: &Path,
    src_root: &Path,
    sources: Vec<PathBuf>,
    policy: ConflictResolution,
    is_move: bool,
) -> Arc<CollectorEventSink> {
    let events = settled_copy_into(engine, archive, src_root, sources, policy, is_move).await;
    assert!(
        events.errors.lock_ignore_poison().is_empty(),
        "the copy-into completes: {:?}",
        events.errors.lock_ignore_poison()
    );
    events
}

/// [`copy_into`], whatever comes of it.
async fn settled_copy_into(
    engine: &TestOperations,
    archive: &Path,
    src_root: &Path,
    sources: Vec<PathBuf>,
    policy: ConflictResolution,
    is_move: bool,
) -> Arc<CollectorEventSink> {
    use cmdr_local::LocalPosixVolume;

    let source_volume: Arc<dyn Volume> = Arc::new(LocalPosixVolume::local_folder(
        "src",
        src_root.to_path_buf(),
        crate::host::testing::pane_order_host(),
    ));
    let events = Arc::new(CollectorEventSink::new());
    engine
        .route_archive_copy_into(
            Arc::clone(&events) as Arc<dyn OperationEventSink>,
            source_volume,
            sources,
            archive.to_path_buf(),
            unique_lane_id(),
            policy,
            0,
            is_move,
            None,
            None,
        )
        .await
        .expect("start copy-into");
    wait_until_async(Duration::from_secs(10), "the copy-into to settle", || {
        !events.complete.lock_ignore_poison().is_empty() || !events.errors.lock_ignore_poison().is_empty()
    })
    .await;
    events
}

async fn compress(
    engine: &TestOperations,
    src_root: &Path,
    sources: Vec<PathBuf>,
    dest: &Path,
) -> Arc<CollectorEventSink> {
    use cmdr_local::LocalVolume;

    let source_volume: Arc<dyn Volume> = Arc::new(LocalVolume::local_folder(
        "src",
        src_root.to_path_buf(),
        crate::host::testing::pane_order_host(),
    ));
    let events = Arc::new(CollectorEventSink::new());
    engine
        .compress_start(
            Arc::clone(&events) as Arc<dyn OperationEventSink>,
            source_volume,
            sources,
            dest.to_path_buf(),
            unique_lane_id(),
            ConflictResolution::Overwrite,
            0,
            None,
            None,
            cmdr_operation_log::types::Initiator::User,
        )
        .await
        .expect("start compress");
    wait_until_async(Duration::from_secs(10), "the compress to settle", || {
        !events.complete.lock_ignore_poison().is_empty() || !events.errors.lock_ignore_poison().is_empty()
    })
    .await;
    assert!(
        events.errors.lock_ignore_poison().is_empty(),
        "the compress completes: {:?}",
        events.errors.lock_ignore_poison()
    );
    events
}

fn files_skipped(events: &CollectorEventSink) -> usize {
    events.complete.lock_ignore_poison()[0].files_skipped
}

/// The archive's root rows, through the app's own reader.
async fn listed_root(archive: &Path) -> (ArchiveVolume, Vec<cmdr_fs::entry::FileEntry>) {
    let parent: Arc<dyn Volume> = Arc::new(InMemoryVolume::new("Parent").with_local_fs_access());
    let volume = ArchiveVolume::new_at(
        parent,
        crate::testing::app_path_of(archive),
        ArchiveFormat::Zip,
        VolumeHost::detached(),
    );
    let rows = volume.list_directory(volume.root(), None).await.expect("the zip lists");
    (volume, rows)
}

/// The bytes the row at `row` reads, as an extract streams them.
async fn read_row(volume: &ArchiveVolume, row: &cmdr_fs::entry::FileEntry) -> Vec<u8> {
    let mut stream = volume.open_read_stream(&row.path).await.expect("the row opens");
    let mut bytes = Vec::new();
    while let Some(chunk) = stream.next_chunk().await {
        bytes.extend_from_slice(&chunk.expect("a chunk"));
    }
    bytes
}

/// `..\notes.txt` is an ordinary macOS name, and in a zip it would read as `../notes.txt`, which no
/// list shows. The move is refused by that name, as a compress is, so every original stays.
#[tokio::test]
async fn moving_in_a_name_the_archive_reader_would_hide_is_refused_and_keeps_every_original() {
    let engine = TestOperations::new();
    let tmp = tempfile::tempdir().expect("tempdir");
    let archive = tmp.path().join("a.zip");
    write_multi_zip(&archive, &[("keep.txt", b"k")]);
    let before = std::fs::read(&archive).expect("read the zip");
    let src_root = tmp.path().join("src");
    std::fs::create_dir_all(&src_root).expect("mkdir src");
    let sources: Vec<PathBuf> = ["fine.txt", r"..\notes.txt"].map(|name| src_root.join(name)).into();
    for source in &sources {
        std::fs::write(source, b"the only copy").expect("write a source");
    }

    let policy = ConflictResolution::Overwrite;
    let events = settled_copy_into(&engine, &archive, &src_root, sources.clone(), policy, true).await;

    let errors = events.errors.lock_ignore_poison();
    assert!(
        matches!(
            &errors[0].error,
            WriteOperationError::ArchiveEntryNameRefused { entry, reason: ArchiveNameRefusal::ParentTraversal }
                if entry == r"..\notes.txt"
        ),
        "{errors:?}"
    );
    assert_eq!(std::fs::read(&archive).expect("reread the zip"), before);
    for source in &sources {
        assert_eq!(std::fs::read(source).expect("the original stays"), b"the only copy");
    }
}

/// The round trip: a local name copied in lists as the very row the local disk lists it as,
/// whose native name is the source's bytes and whose content is the source's.
#[tokio::test]
async fn a_literal_escape_range_name_copied_into_a_zip_lists_and_reads_back_as_itself() {
    let engine = TestOperations::new();
    let tmp = tempfile::tempdir().expect("tempdir");
    let archive = tmp.path().join("a.zip");
    write_multi_zip(&archive, &[("keep.txt", b"k")]);
    let src_root = tmp.path().join("src");
    std::fs::create_dir_all(&src_root).expect("mkdir src");
    std::fs::write(src_root.join(LITERAL_NAME), b"plane 16").expect("write the source");

    let events = copy_into(
        &engine,
        &archive,
        &src_root,
        vec![src_root.join(LITERAL_NAME)],
        ConflictResolution::Stop,
        false,
    )
    .await;

    assert_eq!(files_skipped(&events), 0);
    assert_eq!(
        read_entry(&archive, LITERAL_NAME).as_deref(),
        Some(b"plane 16".as_slice())
    );
    let (volume, rows) = listed_root(&archive).await;
    let local_row_name = AppNameBuf::from_native_os(std::ffi::OsStr::new(LITERAL_NAME)).expect("a name");
    let row = rows
        .iter()
        .find(|row| row.name == local_row_name)
        .expect("the copied row lists");
    assert_eq!(
        row.name.to_native_posix().expect("a native name").as_ref(),
        LITERAL_NAME.as_bytes(),
        "an extract lands the source's own name"
    );
    assert_eq!(read_row(&volume, row).await, b"plane 16");
}

/// A compress wrote a listed child's APP spelling into the zip: four byte-escape code points
/// where the disk holds one U+10FEE9, a name that lists, shows, and extracts as another.
#[tokio::test]
async fn a_compress_writes_a_literal_escape_range_name_as_its_own_text() {
    let engine = TestOperations::new();
    let tmp = tempfile::tempdir().expect("tempdir");
    let src_root = tmp.path().join("src");
    std::fs::create_dir_all(src_root.join("project")).expect("mkdir");
    std::fs::write(src_root.join("project").join(LITERAL_NAME), b"plane 16").expect("write the child");
    std::fs::write(src_root.join(LITERAL_NAME), b"top").expect("write the top");
    let dest = tmp.path().join("out.zip");

    let events = compress(
        &engine,
        &src_root,
        vec![src_root.join("project"), src_root.join(LITERAL_NAME)],
        &dest,
    )
    .await;

    assert_eq!(files_skipped(&events), 0);
    let child = format!("project/{LITERAL_NAME}");
    assert_eq!(read_entry(&dest, &child).as_deref(), Some(b"plane 16".as_slice()));
    assert_eq!(read_entry(&dest, LITERAL_NAME).as_deref(), Some(b"top".as_slice()));
    let (volume, rows) = listed_root(&dest).await;
    let local_row_name = AppNameBuf::from_native_os(std::ffi::OsStr::new(LITERAL_NAME)).expect("a name");
    let row = rows
        .iter()
        .find(|row| row.name == local_row_name)
        .expect("the top row lists");
    assert_eq!(read_row(&volume, row).await, b"top");
}

#[cfg(target_os = "linux")]
mod not_utf8 {
    use super::*;
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    const RAW: &[u8] = b"caf\xE9.txt";
    /// What a lossy read of [`RAW`] spells, a real name another entry may hold.
    const LOOK_ALIKE: &str = "caf\u{FFFD}.txt";

    fn raw() -> &'static OsStr {
        OsStr::from_bytes(RAW)
    }

    /// Every entry name the zip at `path` stores, as raw bytes.
    fn raw_entry_names(path: &Path) -> Vec<Vec<u8>> {
        let mut archive = ZipArchive::new(std::fs::File::open(path).expect("open the zip")).expect("the zip parses");
        let mut names: Vec<Vec<u8>> = (0..archive.len())
            .map(|i| archive.by_index_raw(i).expect("a raw entry").name_raw().to_vec())
            .collect();
        names.sort();
        names
    }

    /// A top-level source the zip can't name was `continue`d past uncounted: the copy said
    /// it was done, and a move deleted every source it believed it had carried.
    #[tokio::test]
    async fn a_moved_top_level_source_with_no_text_name_is_kept_and_counted() {
        let engine = TestOperations::new();
        let tmp = tempfile::tempdir().expect("tempdir");
        let archive = tmp.path().join("a.zip");
        write_multi_zip(&archive, &[("keep.txt", b"k")]);
        let src_root = tmp.path().join("src");
        std::fs::create_dir_all(&src_root).expect("mkdir src");
        std::fs::write(src_root.join(raw()), b"latin-1").expect("write the source");
        std::fs::write(src_root.join("plain.txt"), b"plain").expect("write the sibling");

        let events = copy_into(
            &engine,
            &archive,
            &src_root,
            vec![src_root.join(raw()), src_root.join("plain.txt")],
            ConflictResolution::Stop,
            true,
        )
        .await;

        assert_eq!(files_skipped(&events), 1, "the refused source is counted");
        assert!(src_root.join(raw()).exists(), "a move keeps the source it didn't carry");
        assert_eq!(
            raw_entry_names(&archive),
            vec![b"keep.txt".to_vec(), b"plain.txt".to_vec()],
            "no entry for the refused name, under any spelling"
        );
    }

    /// A child joined as `to_string_lossy`, so it landed as `caf\u{FFFD}.txt`, and under
    /// Overwrite replaced the real entry of that name.
    #[tokio::test]
    async fn a_child_with_no_text_name_never_lands_on_a_look_alike_entry() {
        let engine = TestOperations::new();
        let tmp = tempfile::tempdir().expect("tempdir");
        let archive = tmp.path().join("a.zip");
        let look_alike = format!("d/{LOOK_ALIKE}");
        write_multi_zip(&archive, &[(look_alike.as_str(), b"REAL")]);
        let src_root = tmp.path().join("src");
        std::fs::create_dir_all(src_root.join("d")).expect("mkdir src");
        std::fs::write(src_root.join("d").join(raw()), b"latin-1").expect("write the child");
        std::fs::write(src_root.join("d/plain.txt"), b"plain").expect("write the sibling");

        let events = copy_into(
            &engine,
            &archive,
            &src_root,
            vec![src_root.join("d")],
            ConflictResolution::Overwrite,
            true,
        )
        .await;

        assert_eq!(read_entry(&archive, &look_alike).as_deref(), Some(b"REAL".as_slice()));
        assert_eq!(
            read_entry(&archive, "d/plain.txt").as_deref(),
            Some(b"plain".as_slice())
        );
        assert_eq!(files_skipped(&events), 1, "the refused child is counted");
        assert!(
            src_root.join("d").join(raw()).exists(),
            "a move keeps the tree it didn't carry whole"
        );
    }

    /// A compress wrote the top-level name lossily and a child's app spelling (a byte escape),
    /// neither the disk's name.
    #[tokio::test]
    async fn a_compress_refuses_names_with_no_text_and_counts_them() {
        let engine = TestOperations::new();
        let tmp = tempfile::tempdir().expect("tempdir");
        let src_root = tmp.path().join("src");
        std::fs::create_dir_all(src_root.join("project")).expect("mkdir");
        std::fs::write(src_root.join("project").join(raw()), b"child").expect("write the child");
        std::fs::write(src_root.join("project/plain.txt"), b"plain").expect("write the sibling");
        std::fs::write(src_root.join(raw()), b"top").expect("write the top");
        let dest = tmp.path().join("out.zip");

        let events = compress(
            &engine,
            &src_root,
            vec![src_root.join("project"), src_root.join(raw())],
            &dest,
        )
        .await;

        assert_eq!(
            raw_entry_names(&dest),
            vec![b"project/".to_vec(), b"project/plain.txt".to_vec()],
            "only the names a zip holds as text"
        );
        assert_eq!(files_skipped(&events), 2);
    }
}
