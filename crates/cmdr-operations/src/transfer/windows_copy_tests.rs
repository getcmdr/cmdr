//! The `CopyFileExW` arm, end to end through the landing (`copy_file_using`): what it
//! carries (alternate data streams, attributes, dates), and that cancel, pause, and
//! progress stay as honest as the chunked loop's. Windows' CI lane runs these.

use std::os::windows::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::testing::TestDir;

use super::super::chunked_copy::chunk_park;
use super::super::copy_strategy::{
    LocalCopyStrategy, StrategyCopyOutcome, copy_file_using, select_local_copy_strategy,
};
use super::*;
use crate::host::Announced;
use crate::overwrite::PostLanding;
use crate::state::WriteOperationState;
use crate::testing::TestOperations;

const READONLY: u32 = 0x1;
const HIDDEN: u32 = 0x2;
const NOT_CONTENT_INDEXED: u32 = 0x2000;

/// Big enough that `CopyFileExW` reports more than one chunk on a plain NTFS drive.
const BIG: usize = 32 * 1024 * 1024;

fn running_state(engine: &TestOperations) -> Arc<WriteOperationState> {
    Arc::new(engine.new_operation_state(Duration::from_millis(50)))
}

fn copy(
    state: &Arc<WriteOperationState>,
    source: &Path,
    dest: &Path,
    replacing: bool,
    progress: Option<ChunkedCopyProgressFn>,
) -> Result<StrategyCopyOutcome, WriteOperationError> {
    copy_file_using(
        LocalCopyStrategy::WindowsCopyFileEx,
        state,
        source,
        Announced::assumed(dest),
        replacing,
        PostLanding::Apply,
        progress,
    )
}

fn stream(path: &Path, name: &str) -> PathBuf {
    PathBuf::from(format!("{}:{name}", path.display()))
}

fn attributes(path: &Path) -> u32 {
    std::fs::symlink_metadata(path)
        .expect("the item exists")
        .file_attributes()
}

fn set_attributes(path: &Path, attributes: u32) {
    use std::os::windows::ffi::OsStrExt as _;
    use windows_sys::Win32::Storage::FileSystem::SetFileAttributesW;
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    // SAFETY: `wide` is a NUL-terminated UTF-16 path that outlives the call, which only reads it.
    let ok = unsafe { SetFileAttributesW(wide.as_ptr(), attributes) };
    assert_ne!(ok, 0, "set the fixture's attributes: {}", io::Error::last_os_error());
}

fn names_in(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .expect("list the folder")
        .map(|entry| entry.expect("an entry").file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

fn patterned(len: usize) -> Vec<u8> {
    (0..len).map(|i| (i % 251) as u8).collect()
}

#[test]
fn windows_selects_copy_file_ex_for_a_local_pair() {
    let dir = TestDir::new("windows_copy_selects");
    assert_eq!(
        select_local_copy_strategy(&dir.join("a"), &dir.join("b")),
        LocalCopyStrategy::WindowsCopyFileEx
    );
}

/// The alternate data streams ride along, Mark of the Web among them: the chunked loop
/// dropped every one, so a downloaded installer lost its "from the internet" mark.
#[test]
fn a_copy_carries_alternate_data_streams_and_the_mark_of_the_web() {
    let engine = TestOperations::new();
    let dir = TestDir::new("windows_copy_ads");
    let (src, dst) = (dir.join("setup.exe"), dir.join("copied.exe"));
    std::fs::write(&src, b"main stream").unwrap();
    let zone = b"[ZoneTransfer]\r\nZoneId=3\r\n";
    std::fs::write(stream(&src, "Zone.Identifier"), zone).unwrap();
    std::fs::write(stream(&src, "cmdr.test"), b"a second stream").unwrap();
    let tags = "com.apple.metadata:_kMDItemUserTags".as_ref();
    cmdr_fs::metadata::set_xattr_at(&src, tags, b"red").unwrap();

    let outcome = copy(&running_state(&engine), &src, &dst, false, None).expect("the copy lands");

    assert_eq!(outcome.bytes, 11, "the main stream's length, as the chunked arm counts");
    assert!(outcome.data_covered);
    assert_eq!(std::fs::read(&dst).unwrap(), b"main stream");
    assert_eq!(std::fs::read(stream(&dst, "Zone.Identifier")).unwrap(), zone);
    assert_eq!(std::fs::read(stream(&dst, "cmdr.test")).unwrap(), b"a second stream");
    assert_eq!(
        cmdr_fs::metadata::xattr_at(&dst, tags).unwrap().as_deref(),
        Some(&b"red"[..])
    );
}

/// Every attribute rides along. Read-only (Windows' Locked) goes on AFTER the landing,
/// like every flag: an Overwrite's landing syncs its temp through a write open first,
/// which a read-only temp would refuse.
#[test]
fn a_copy_carries_the_attributes_and_lands_read_only_last() {
    let engine = TestOperations::new();
    let dir = TestDir::new("windows_copy_attributes");
    let (src, dst) = (dir.join("frozen.txt"), dir.join("theirs.txt"));
    std::fs::write(&src, b"new bytes").unwrap();
    std::fs::write(&dst, b"the user's bytes").unwrap();
    set_attributes(&src, READONLY | HIDDEN | NOT_CONTENT_INDEXED);

    copy(&running_state(&engine), &src, &dst, true, None).expect("the Overwrite lands");

    let landed = attributes(&dst);
    for (bit, name) in [
        (READONLY, "read-only"),
        (HIDDEN, "hidden"),
        (NOT_CONTENT_INDEXED, "not content indexed"),
    ] {
        assert_ne!(landed & bit, 0, "carried along: {name}, in {landed:#x}");
    }
    assert_eq!(std::fs::read(&dst).unwrap(), b"new bytes");
    assert_eq!(names_in(&dir), ["frozen.txt", "theirs.txt"], "no temp or aside left");
    set_attributes(&src, 0x80);
    set_attributes(&dst, 0x80);
}

/// The source's creation date and mtime land too: `CopyFileExW` keeps the mtime but
/// stamps a new creation date, so the arm puts the source's on, as the chunked arm does.
#[test]
fn a_copy_keeps_the_creation_date_and_the_mtime() {
    use std::os::windows::fs::FileTimesExt as _;

    let engine = TestOperations::new();
    let dir = TestDir::new("windows_copy_dates");
    let (src, dst) = (dir.join("old.txt"), dir.join("copied.txt"));
    std::fs::write(&src, b"dated").unwrap();
    let created = std::time::UNIX_EPOCH + Duration::from_secs(1_500_000_000);
    let modified = std::time::UNIX_EPOCH + Duration::from_secs(1_600_000_000);
    std::fs::File::options()
        .write(true)
        .open(&src)
        .unwrap()
        .set_times(std::fs::FileTimes::new().set_created(created).set_modified(modified))
        .unwrap();

    copy(&running_state(&engine), &src, &dst, false, None).expect("the copy lands");

    let meta = std::fs::metadata(&dst).unwrap();
    assert_eq!(meta.created().unwrap(), created);
    assert_eq!(meta.modified().unwrap(), modified);
}

/// A cancel mid-file answers `Cancelled`, and nothing is left: no temp, no destination.
/// `CopyFileExW` deletes its own partial when its routine answers `PROGRESS_CANCEL`.
#[test]
fn a_cancel_mid_file_leaves_no_partial() {
    let engine = TestOperations::new();
    let dir = TestDir::new("windows_copy_cancel");
    let (src, dst) = (dir.join("big.bin"), dir.join("copied.bin"));
    std::fs::write(&src, patterned(BIG)).unwrap();
    let op = engine.register_state("test-windows-copy-cancel", running_state(&engine));
    let state = Arc::clone(op.state());
    let park = chunk_park::park_after(&src, 1);
    let copying = {
        let (state, src, dst) = (Arc::clone(&state), src.clone(), dst.clone());
        std::thread::spawn(move || copy(&state, &src, &dst, false, None).map(|outcome| outcome.bytes))
    };

    assert!(
        park.wait_until_parked(Duration::from_secs(10)).is_some(),
        "the copy got going"
    );
    engine.cancel_write_operation(op.id(), false);
    park.release();
    let result = copying.join().expect("the copy thread");

    assert!(
        matches!(result, Err(WriteOperationError::Cancelled { .. })),
        "{result:?}"
    );
    assert_eq!(names_in(&dir), ["big.bin"], "no partial at any name");
}

/// A stop that's already there when the copy starts: the first callback cancels.
#[test]
fn a_cancel_before_the_first_byte_leaves_nothing() {
    let engine = TestOperations::new();
    let dir = TestDir::new("windows_copy_precancel");
    let (src, dst) = (dir.join("a.bin"), dir.join("b.bin"));
    std::fs::write(&src, patterned(1024 * 1024)).unwrap();
    let state = running_state(&engine);
    state.intent().set_for_test(crate::OperationIntent::Stopped);

    let result = copy(&state, &src, &dst, false, None);

    assert!(matches!(result, Err(WriteOperationError::Cancelled { .. })));
    assert_eq!(names_in(&dir), ["a.bin"]);
}

/// Progress only moves forward and ends at the main stream's size, the number the scan
/// counted, even though `CopyFileExW` counts the alternate streams' bytes on top.
#[test]
fn progress_is_monotonic_and_ends_at_the_main_streams_size() {
    let engine = TestOperations::new();
    let dir = TestDir::new("windows_copy_progress");
    let (src, dst) = (dir.join("big.bin"), dir.join("copied.bin"));
    std::fs::write(&src, patterned(BIG)).unwrap();
    std::fs::write(stream(&src, "cmdr.big"), patterned(4 * 1024 * 1024)).unwrap();
    let seen = std::cell::RefCell::new(Vec::new());
    let record = |done: u64, total: u64| seen.borrow_mut().push((done, total));

    copy(&running_state(&engine), &src, &dst, false, Some(&record)).expect("the copy lands");

    let seen = seen.into_inner();
    let total = BIG as u64;
    assert!(!seen.is_empty());
    assert!(seen.iter().all(|&(done, t)| t == total && done <= total), "{seen:?}");
    assert!(seen.windows(2).all(|pair| pair[0].0 < pair[1].0), "{seen:?}");
    assert_eq!(seen.last().map(|&(done, _)| done), Some(total));
}

/// A pause holds the copy mid-file (the routine parks on this thread), and a resume
/// finishes it with every byte.
#[test]
fn a_pause_parks_mid_file_and_a_resume_finishes_it() {
    let engine = TestOperations::new();
    let dir = TestDir::new("windows_copy_pause");
    let (src, dst) = (dir.join("big.bin"), dir.join("copied.bin"));
    let content = patterned(BIG);
    std::fs::write(&src, &content).unwrap();
    let state = running_state(&engine);
    let park = chunk_park::park_after(&src, 1);
    let copying = {
        let (state, src, dst) = (Arc::clone(&state), src.clone(), dst.clone());
        std::thread::spawn(move || copy(&state, &src, &dst, false, None).map(|outcome| outcome.bytes))
    };

    assert!(park.wait_until_parked(Duration::from_secs(10)).is_some());
    state.pause_gate.pause();
    park.release();
    // allowed-test-sleep: the subject is that nothing happens while paused.
    std::thread::sleep(Duration::from_millis(500));
    assert!(!copying.is_finished(), "a paused copy holds mid-file");
    assert!(!dst.exists());

    state.pause_gate.resume();
    let bytes = copying
        .join()
        .expect("the copy thread")
        .expect("the resumed copy lands");
    assert_eq!(bytes, BIG as u64);
    assert_eq!(std::fs::read(&dst).unwrap(), content);
}

/// Only the "this call can't do that here" codes fall back to the chunked loop; a full
/// disk or a denied access is the file's real answer.
#[test]
fn only_unsupported_codes_fall_back_to_the_chunked_loop() {
    use windows_sys::Win32::Foundation::{
        ERROR_ACCESS_DENIED, ERROR_DISK_FULL, ERROR_INVALID_FUNCTION, ERROR_NOT_SUPPORTED,
    };
    let code = |code: u32| io::Error::from_raw_os_error(i32::try_from(code).expect("a Win32 code fits"));
    assert!(cant_apply(&code(ERROR_NOT_SUPPORTED)));
    assert!(cant_apply(&code(ERROR_INVALID_FUNCTION)));
    assert!(!cant_apply(&code(ERROR_DISK_FULL)));
    assert!(!cant_apply(&code(ERROR_ACCESS_DENIED)));
    assert!(!cant_apply(&io::Error::from(io::ErrorKind::Unsupported)));
}
