//! What the write engines do with a file whose name isn't UTF-8, on Linux (APFS and
//! HFS+ refuse such a name with `EILSEQ`, so macOS can't make one).
//!
//! Two kinds of pin:
//!
//! - **Guards**: copying, moving, or deleting a FOLDER that holds such a name
//!   takes the child along, whichever route the walk takes (the raw `OsStr`, or a
//!   pane's listing, whose row now spells the name losslessly).
//! - **The lossless-name change** (#1236), marked ❗: the row a listing builds used to
//!   carry a lossy name and path (`caf\u{FFFD}.txt`), so every route addressing the
//!   file by that row missed it or acted on a UTF-8 sibling literally named
//!   `caf\u{FFFD}.txt`. Those cells flipped on purpose (B7, app-path plan 10f): the row
//!   is the escaped spelling now, and each route reaches the file. The cells that send
//!   the lossy TEXT itself still pin that such text names the sibling, ❌ never the file.

#![cfg(target_os = "linux")] // Only Linux makes a non-UTF-8 name (APFS refuses it, NTFS names are UTF-16)

use cmdr_fs::app_path;
use cmdr_fs::app_path::AppPath;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::volume::{DEFAULT_VOLUME_ID, InMemoryVolume, Volume, WatchCoverage};
use cmdr_listing::testing::{TestListing, TestListingGuard, WatchCoverageVolume};

use crate::delete::delete_files_with_progress_inner;
use crate::event_sinks::CollectorEventSink;
use crate::host::testing::PaneListings;
use crate::testing::TestOperations;
use crate::testing::bench::BenchEngine;
use crate::transfer::copy::copy_files_with_progress_inner;
use crate::transfer::move_op::move_files_with_progress_inner;
use crate::transfer::volume::copy_volumes_with_progress;
use crate::types::{
    ConflictResolution, VolumeCopyConfig, WriteOperationConfig, WriteOperationError, WriteOperationType,
};

/// The non-UTF-8 name: `café.txt` in Latin-1.
const RAW: &[u8] = b"caf\xe9.txt";
/// What every lossy route spells it as, and the UTF-8 sibling's literal name.
const LOSSY: &str = "caf\u{FFFD}.txt";

fn raw() -> &'static OsStr {
    OsStr::from_bytes(RAW)
}

/// A scratch dir holding `src/d/caf\xe9.txt` ("raw") and an empty `dst/`; with
/// `with_sibling`, `d` also holds the UTF-8 `caf\u{FFFD}.txt` ("sibling").
struct Fixture {
    _work: tempfile::TempDir,
    d: PathBuf,
    dst: PathBuf,
}

fn fixture(with_sibling: bool) -> Fixture {
    let work = tempfile::tempdir().expect("scratch");
    let d = work.path().join("src").join("d");
    fs::create_dir_all(&d).expect("d");
    fs::write(d.join(raw()), b"raw").expect("the non-UTF-8 file");
    if with_sibling {
        fs::write(d.join(LOSSY), b"sibling").expect("the U+FFFD sibling");
    }
    let dst = work.path().join("dst");
    fs::create_dir_all(&dst).expect("dst");
    Fixture { _work: work, d, dst }
}

/// `dir`'s children as raw names with their contents, sorted by name bytes.
fn contents_of(dir: &Path) -> Vec<(OsString, Vec<u8>)> {
    let mut children: Vec<_> = cmdr_fs::dir_read::read_dir(dir)
        .unwrap_or_else(|e| panic!("read {}: {e}", dir.display()))
        .map(|entry| {
            let entry = entry.expect("a dir entry");
            (entry.file_name(), fs::read(entry.path()).expect("a readable file"))
        })
        .collect();
    children.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
    children
}

fn raw_file(contents: &[u8]) -> (OsString, Vec<u8>) {
    (raw().to_os_string(), contents.to_vec())
}

fn lossy_file(contents: &[u8]) -> (OsString, Vec<u8>) {
    (OsString::from(LOSSY), contents.to_vec())
}

// ── Guards: the folder's raw-named child goes along ───────────────────

#[test]
fn a_local_copy_of_a_folder_takes_its_non_utf8_child_along() {
    let f = fixture(false);
    BenchEngine::new()
        .copy_local(std::slice::from_ref(&f.d), &f.dst)
        .expect("the copy");
    assert_eq!(contents_of(&f.dst.join("d")), vec![raw_file(b"raw")]);
    assert_eq!(contents_of(&f.d), vec![raw_file(b"raw")], "the source stays");
}

#[test]
fn a_local_move_of_a_folder_takes_its_non_utf8_child_along() {
    let f = fixture(false);
    let engine = TestOperations::new();
    let op_id = "op-move-non-utf8";
    engine.status().register(op_id, WriteOperationType::Move, vec![]);
    let state = Arc::new(engine.new_operation_state(Duration::ZERO));
    move_files_with_progress_inner(
        &CollectorEventSink::new(),
        op_id,
        &state,
        std::slice::from_ref(&f.d),
        &f.dst,
        &WriteOperationConfig::default(),
    )
    .expect("the move");
    engine.status().unregister(op_id);
    assert_eq!(contents_of(&f.dst.join("d")), vec![raw_file(b"raw")]);
    assert!(!f.d.exists(), "the source folder is gone");
}

#[test]
fn a_local_delete_of_a_folder_removes_its_non_utf8_child() {
    let f = fixture(false);
    BenchEngine::new()
        .delete_local(std::slice::from_ref(&f.d))
        .expect("the delete");
    assert!(!f.d.exists(), "the folder and its child are gone");
}

// ── ❗ The listing oracle hands the walk the lossy row path ───────────

/// An engine whose panes show `d` on the local volume, the way an open pane
/// does: the walk takes `d`'s children from the listing (`walk_cached_entries`)
/// instead of reading the disk. The rows come from the real local lister.
fn engine_with_a_pane_on(d: &Path) -> (TestOperations, TestListingGuard) {
    let panes = PaneListings::new();
    panes.show_volume(
        DEFAULT_VOLUME_ID,
        Arc::new(WatchCoverageVolume::new(DEFAULT_VOLUME_ID, WatchCoverage::EveryWriter)) as Arc<dyn Volume>,
    );
    let rows = tokio::runtime::Runtime::new()
        .expect("a runtime for the listing")
        .block_on(
            BenchEngine::new()
                .local_volume("/")
                .list_directory(&AppPath::legacy_unchecked(d), None),
        )
        .expect("the pane's listing");
    let guard = TestListing::new()
        .volume(DEFAULT_VOLUME_ID)
        .path(d)
        .entries(rows)
        .insert(panes.panes(), "non-utf8-pane");
    (TestOperations::seeing(&panes), guard)
}

fn renaming() -> WriteOperationConfig {
    WriteOperationConfig {
        conflict_resolution: ConflictResolution::Rename,
        ..WriteOperationConfig::default()
    }
}

fn copy_with(engine: &TestOperations, d: &Path, dst: &Path) -> Result<(), WriteOperationError> {
    let state = Arc::new(engine.new_operation_state(Duration::ZERO));
    copy_files_with_progress_inner(
        &CollectorEventSink::new(),
        "op-copy-pane-open",
        &state,
        &[d.to_path_buf()],
        dst,
        &renaming(),
    )
}

/// ❗ Flipped by the lossless-name change (#1236): with `d` open in a pane, the copy scan
/// takes the child from the listing under its escaped row path, which names the file, so
/// the copy takes it along as the copy with no pane open does (it used to fail on the lossy
/// row path, which named no file).
#[test]
fn with_the_folder_open_in_a_pane_a_local_copy_takes_the_non_utf8_child_along() {
    let f = fixture(false);
    let (engine, _listing) = engine_with_a_pane_on(&f.d);
    copy_with(&engine, &f.d, &f.dst).expect("the copy");
    assert_eq!(contents_of(&f.dst.join("d")), vec![raw_file(b"raw")]);
}

/// ❗ Flipped by the lossless-name change (#1236): with the U+FFFD sibling beside it and `d`
/// open in a pane, each row carries its own file's path, so the copy lands both files as
/// themselves (it used to land the SIBLING twice and the non-UTF-8 file never).
#[test]
fn with_the_folder_open_in_a_pane_a_local_copy_copies_both_files_as_themselves() {
    let f = fixture(true);
    let (engine, _listing) = engine_with_a_pane_on(&f.d);
    copy_with(&engine, &f.d, &f.dst).expect("the copy reports success");
    assert_eq!(
        contents_of(&f.dst.join("d")),
        vec![raw_file(b"raw"), lossy_file(b"sibling")],
        "each file landed once, as itself"
    );
}

/// ❗ Flipped by the lossless-name change (#1236): with `d` open in a pane, a delete of `d`
/// takes the child's escaped row path from the listing, which names the file, so `d` and
/// its non-UTF-8 child are gone (the lossy row path used to name nothing, so the delete
/// reported success and left both on disk).
#[test]
fn with_the_folder_open_in_a_pane_a_local_delete_removes_the_folder_and_its_non_utf8_child() {
    let f = fixture(false);
    let (engine, _listing) = engine_with_a_pane_on(&f.d);
    let state = Arc::new(engine.new_operation_state(Duration::ZERO));
    delete_files_with_progress_inner(
        &CollectorEventSink::new(),
        "op-delete-pane-open",
        &state,
        std::slice::from_ref(&f.d),
        &WriteOperationConfig::default(),
    )
    .expect("the delete reports success");
    assert!(!f.d.exists(), "the folder and its child are gone");
}

// ── A name made from the non-UTF-8 name keeps its bytes ───────────────

/// #1316: a Rename-on-conflict copy of the non-UTF-8 file onto a folder that already
/// holds it lands as the bytes `caf\xE9 (1).txt`, a name made from the source's own
/// bytes, where the lossy candidate was `caf\u{FFFD} (1).txt`.
#[test]
fn a_rename_on_conflict_copy_of_a_non_utf8_file_numbers_its_own_bytes() {
    let f = fixture(false);
    fs::write(f.dst.join(raw()), b"already there").expect("the conflicting file");
    let engine = TestOperations::new();
    let state = Arc::new(engine.new_operation_state(Duration::ZERO));
    copy_files_with_progress_inner(
        &CollectorEventSink::new(),
        "op-copy-rename-non-utf8",
        &state,
        &[f.d.join(raw())],
        &f.dst,
        &renaming(),
    )
    .expect("the copy");
    assert_eq!(
        contents_of(&f.dst),
        vec![
            (OsString::from_vec(b"caf\xe9 (1).txt".to_vec()), b"raw".to_vec()),
            raw_file(b"already there"),
        ]
    );
}

/// A chosen leaf is APP text: the transfer dialog sends an untouched box's leaf as the source's
/// own name, escape and all. The local copy lands it under the bytes the escape stands for,
/// ❌ never the escape's own UTF-8 (`caf` + U+10FEE9, a file named something else: seen on
/// the Linux E2E, `escape-catch-all.spec.ts`).
#[test]
fn a_local_copy_named_by_the_escaped_spelling_lands_the_raw_bytes() {
    let f = fixture(false);
    let escaped = app_path::escape_bytes(RAW).into_owned();
    let engine = TestOperations::new();
    let state = Arc::new(engine.new_operation_state(Duration::ZERO));
    copy_files_with_progress_inner(
        &CollectorEventSink::new(),
        "op-copy-named-non-utf8",
        &state,
        &[f.d.join(raw())],
        &f.dst,
        &WriteOperationConfig {
            leaves: crate::types::TransferLeaves::single(escaped),
            ..WriteOperationConfig::default()
        },
    )
    .expect("the copy");
    assert_eq!(contents_of(&f.dst), vec![raw_file(b"raw")]);
}

/// A chosen leaf no native name spells (the other alphabet's escape) is refused at the
/// local start's check, ❌ never joined as its app text.
#[test]
fn a_chosen_leaf_no_native_name_spells_is_refused() {
    let leaves = crate::types::TransferLeaves::single(app_path::escape_units(&[0xD800]));
    let refused = crate::validation::validate_landings_are_distinct(&[PathBuf::from("/src/a.txt")], &leaves);
    assert!(
        matches!(refused, Err(WriteOperationError::InvalidName { .. })),
        "{refused:?}"
    );
}

// ── ❗ The volume engine: local disk to an in-memory volume ───────────

async fn copy_to_memory(f: &Fixture) -> (Result<(), WriteOperationError>, Vec<(String, String, Option<u64>)>) {
    let engine = TestOperations::new();
    let dest = Arc::new(InMemoryVolume::new("mem"));
    dest.create_directory(app_path!("/dst")).await.expect("/dst");
    let state = Arc::new(engine.new_operation_state(Duration::ZERO));
    let outcome = copy_volumes_with_progress(
        Arc::new(CollectorEventSink::new()),
        "op-volume-copy",
        &state,
        BenchEngine::new().local_volume("/"),
        &crate::testing::app_paths_of(std::slice::from_ref(&f.d)),
        Arc::clone(&dest) as Arc<dyn Volume>,
        &crate::testing::app_path_of(Path::new("/dst")),
        &VolumeCopyConfig {
            conflict_resolution: ConflictResolution::Rename,
            ..VolumeCopyConfig::default()
        },
    )
    .await
    .map_err(|failure| failure.error);
    let mut landed: Vec<_> = dest
        .list_directory(app_path!("/dst/d"), None)
        .await
        .unwrap_or_default()
        .into_iter()
        .map(|entry| {
            (
                entry.name.wire().into_owned(),
                entry.path.wire().into_owned(),
                entry.size,
            )
        })
        .collect();
    landed.sort();
    (outcome, landed)
}

/// ❗ Flipped by the lossless-name change (#1236): the volume engine's scan of a local folder
/// hands the copy the child's escaped path, so a copy of `d` onto another volume lands the
/// file under its own escaped name (it used to fail on the lossy path, which named no file).
#[tokio::test(flavor = "multi_thread")]
async fn a_volume_copy_of_the_folder_takes_the_non_utf8_child_along() {
    let f = fixture(false);
    let (outcome, landed) = copy_to_memory(&f).await;
    outcome.expect("the copy");
    assert_eq!(
        landed,
        vec![(
            "caf\u{10FEE9}.txt".to_string(),
            "/dst/d/caf\u{10FEE9}.txt".to_string(),
            Some(3)
        )]
    );
}

/// ❗ Flipped by the lossless-name change (#1236): with the U+FFFD sibling beside it, the
/// volume copy of `d` lands each file once, as itself (it used to land the sibling twice and
/// the non-UTF-8 file never, both rows carrying the sibling's path).
#[tokio::test(flavor = "multi_thread")]
async fn a_volume_copy_of_the_folder_copies_both_files_as_themselves() {
    let f = fixture(true);
    let (outcome, landed) = copy_to_memory(&f).await;
    outcome.expect("the copy reports success");
    let sibling_size = Some(b"sibling".len() as u64);
    assert_eq!(
        landed,
        vec![
            (LOSSY.to_string(), format!("/dst/d/{LOSSY}"), sibling_size),
            (
                "caf\u{10FEE9}.txt".to_string(),
                "/dst/d/caf\u{10FEE9}.txt".to_string(),
                Some(3)
            ),
        ]
    );
}

// ── ❗ An op on the row path itself ────────────────────────────────────

/// The lossy look-alike TEXT names no file here: a delete sent that path (what a non-UTF-8
/// name's row carried before 10f; it carries the escaped path now) misses the file.
#[test]
fn a_delete_of_the_lossy_row_path_misses_the_file() {
    let f = fixture(false);
    let outcome = BenchEngine::new().delete_local(&[f.d.join(LOSSY)]);
    let lossy_path = f.d.join(LOSSY).display().to_string();
    assert!(
        matches!(&outcome, Err(WriteOperationError::IoError { path, .. }) if *path == lossy_path),
        "the delete looked for the lossy path: {outcome:?}"
    );
    assert_eq!(contents_of(&f.d), vec![raw_file(b"raw")], "the file stays");
}

/// With a UTF-8 sibling literally named `caf\u{FFFD}.txt`, the lossy look-alike TEXT is the
/// SIBLING's path: a delete sent it removes the sibling (why the non-UTF-8 file's row
/// carries its escaped path since 10f, ❌ never this text).
#[test]
fn a_delete_of_the_lossy_row_path_deletes_the_literal_sibling() {
    let f = fixture(true);
    BenchEngine::new()
        .delete_local(&[f.d.join(LOSSY)])
        .expect("the delete reports success");
    assert_eq!(
        contents_of(&f.d),
        vec![raw_file(b"raw")],
        "only the picked file is left"
    );
}

// ── The rename check reads an old name as the path it spells ──────────

/// What the rename editor hears for renaming the row named `old_name` in `d`
/// to `new_name`: `(valid, has_conflict, is_case_only_rename)`.
async fn rename_check(d: &Path, old_name: &str, new_name: &str) -> (bool, bool, bool) {
    let engine = TestOperations::new();
    engine.register_local_root();
    let result = engine
        .check_rename_validity_impl(
            crate::testing::app_path_of(d),
            old_name.to_string(),
            new_name.to_string(),
            DEFAULT_VOLUME_ID.to_string(),
        )
        .await
        .priced(|_| false);
    (result.valid, result.has_conflict, result.is_case_only_rename)
}

/// The check rebuilds the old path from the old name it's sent, so the lossy look-alike TEXT
/// names the U+FFFD sibling: an unchanged name reads as a case-only rename of the sibling
/// onto itself. (The editor sends the row's escaped name since 10f, which names the file.)
#[tokio::test(flavor = "multi_thread")]
async fn the_rename_check_reads_the_lossy_sibling_as_the_file_itself() {
    let f = fixture(true);
    assert_eq!(
        rename_check(&f.d, LOSSY, LOSSY).await,
        (true, true, true),
        "valid, a conflict, and a case-only rename of the same file"
    );
    assert_eq!(
        rename_check(&f.d, LOSSY, "new.txt").await,
        (true, false, false),
        "a free name checks out, for the sibling the old path names"
    );
}
