//! A `preview_id` is not authorization to act on a path set.
//!
//! The frontend hands an operation a `preview_id` and a source list. The id
//! proves a scan once happened; it says nothing about WHICH selection was
//! scanned. The local delete walker takes the cached result wholesale and
//! iterates `scan_result.files` — it never looks at its own `sources` again —
//! so an id pointing at a preview of a different tree deletes that other tree.
//! Delete has no rollback, so this is the worst place in the app for a believed
//! fact, and these tests are its fence.

use cmdr_fs::app_path;
use cmdr_fs::app_path::AppPath;
use cmdr_fs::ignore_poison::IgnorePoison as _;
use cmdr_operation_log::types::{Initiator, OperationId};
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use super::super::event_sinks::{CollectorEventSink, CollectorScanPreviewSink};
use super::super::state::{CachedScanResult, FileInfo, WriteOperationState};
use super::super::testing::TestOperations;
use super::super::types::{ScanPreviewPurpose, WriteOperationConfig, WriteOperationError};
use super::volume_walker::delete_volume_files_with_progress_inner;
use super::walker::delete_files_with_progress_inner;
use cmdr_fs::testing::{TestDir, test_volume_id, wait_until_async};
use cmdr_fs::volume::{CopyScanResult, InMemoryVolume, Volume};

fn unique(tag: &str) -> String {
    format!(
        "preview-binding-{tag}-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system clock is after the Unix epoch")
            .as_nanos()
    )
}

/// Reads a file back off the volume, so the assertion checks CONTENT survival
/// rather than just a name. `None` when the path is gone.
async fn read_back(volume: &InMemoryVolume, path: &str) -> Option<Vec<u8>> {
    let mut stream = volume
        .open_read_stream(AppPath::from_normalized(path).expect("a canonical path"))
        .await
        .ok()?;
    let mut collected = Vec::new();
    while let Some(Ok(chunk)) = stream.next_chunk().await {
        collected.extend_from_slice(&chunk);
    }
    Some(collected)
}

fn make_state(engine: &TestOperations) -> Arc<WriteOperationState> {
    Arc::new(engine.new_operation_state(Duration::from_millis(10)))
}

/// Builds the shape `run_scan_preview` (the LOCAL `std::fs` walk) caches over
/// `source_dirs`: a per-file `FileInfo` list plus one `CopyScanResult` per
/// top-level source. `files_per_source` pairs positionally with `source_dirs`.
fn local_preview_of(
    purpose: ScanPreviewPurpose,
    root: &std::path::Path,
    source_dirs: &[PathBuf],
    files_per_source: &[&[PathBuf]],
) -> CachedScanResult {
    let size_of = |f: &PathBuf| fs::metadata(f).map(|m| m.len()).unwrap_or(0);
    let mut files = Vec::new();
    let mut per_path = Vec::new();
    let mut total = 0u64;
    for (source, source_files) in source_dirs.iter().zip(files_per_source) {
        let source_total: u64 = source_files.iter().map(size_of).sum();
        total += source_total;
        for f in *source_files {
            let metadata = fs::symlink_metadata(f).expect("scanned file exists");
            files.push(FileInfo::new(f.clone(), root.to_path_buf(), &metadata));
        }
        per_path.push((
            source.clone(),
            CopyScanResult {
                file_count: source_files.len(),
                dir_count: 0,
                total_bytes: source_total,
                dedup_bytes: source_total,
                top_level_is_directory: true,
                top_level_modified_at: None,
                top_level_created_at: None,
            },
        ));
    }
    CachedScanResult::from_local_walk(
        purpose,
        source_dirs.to_vec(),
        files,
        source_dirs.to_vec(),
        total,
        total,
        per_path,
    )
}

/// **The destructive one.** A delete asked to remove `/keep_me` while the cache
/// holds a preview of `/delete_me` must not touch `/delete_me`.
///
/// The local walker's cache-hit branch takes the whole cached `ScanResult` and
/// then only ever iterates `scan_result.files`, so an unbound cache turns the
/// user's "delete B" into "delete A" with no prompt, no progress line naming A,
/// and nothing to roll back. Pre-fix this fails by `delete_me` disappearing.
#[test]
fn a_local_delete_never_acts_on_a_preview_of_a_different_selection() {
    let root = TestDir::new(&unique("local-delete"));

    let untouched = root.join("delete_me");
    fs::create_dir_all(&untouched).expect("create untouched dir");
    let untouched_file = untouched.join("precious.txt");
    fs::write(&untouched_file, b"the user did not ask for this").expect("write untouched file");

    let requested = root.join("keep_me");
    fs::create_dir_all(&requested).expect("create requested dir");
    let requested_file = requested.join("chosen.txt");
    fs::write(&requested_file, b"this is what was selected").expect("write requested file");

    // A completed preview of the OTHER folder, exactly as the local scan
    // preview would have cached it if the user had scanned that one.
    let engine = TestOperations::new();
    let preview_id = unique("stale-preview");
    engine.stores().previews().insert_scan_result(
        preview_id.clone(),
        local_preview_of(
            ScanPreviewPurpose::Delete,
            &root,
            std::slice::from_ref(&untouched),
            &[std::slice::from_ref(&untouched_file)],
        ),
    );

    let op_id = unique("op");
    let op = engine.register_state(&op_id, make_state(&engine));
    let sink = CollectorEventSink::new();
    let config = WriteOperationConfig {
        preview_id: Some(preview_id),
        ..WriteOperationConfig::default()
    };

    let result = delete_files_with_progress_inner(
        &sink,
        &OperationId::from_wire(&op_id),
        op.state(),
        std::slice::from_ref(&requested),
        &config,
    );

    assert!(
        result.is_ok(),
        "the delete of the requested folder must succeed: {result:?}"
    );
    assert!(
        untouched_file.exists(),
        "a preview of another folder must never authorize deleting it"
    );
    assert!(
        !requested_file.exists(),
        "the folder the user actually selected must be deleted"
    );
}

/// The same binding, one layer up: the requested source is a SUBSET of what the
/// preview walked. The cached file list is a superset, so believing it deletes
/// a sibling the user deselected between the scan and the confirm.
#[test]
fn a_local_delete_never_acts_on_a_preview_covering_more_than_was_asked_for() {
    let root = TestDir::new(&unique("local-delete-subset"));

    let requested = root.join("selected");
    fs::create_dir_all(&requested).expect("create selected dir");
    let requested_file = requested.join("a.txt");
    fs::write(&requested_file, b"selected").expect("write selected file");

    let deselected = root.join("deselected");
    fs::create_dir_all(&deselected).expect("create deselected dir");
    let deselected_file = deselected.join("b.txt");
    fs::write(&deselected_file, b"deselected").expect("write deselected file");

    // The preview walked BOTH folders; the operation asks for one.
    let engine = TestOperations::new();
    let preview_id = unique("superset-preview");
    engine.stores().previews().insert_scan_result(
        preview_id.clone(),
        local_preview_of(
            ScanPreviewPurpose::Delete,
            &root,
            &[requested.clone(), deselected.clone()],
            &[
                std::slice::from_ref(&requested_file),
                std::slice::from_ref(&deselected_file),
            ],
        ),
    );

    let op_id = unique("op-subset");
    let op = engine.register_state(&op_id, make_state(&engine));
    let sink = CollectorEventSink::new();
    let config = WriteOperationConfig {
        preview_id: Some(preview_id),
        ..WriteOperationConfig::default()
    };

    let result = delete_files_with_progress_inner(
        &sink,
        &OperationId::from_wire(&op_id),
        op.state(),
        std::slice::from_ref(&requested),
        &config,
    );

    assert!(result.is_ok(), "the delete must succeed: {result:?}");
    assert!(
        deselected_file.exists(),
        "a source dropped from the selection after the scan must survive"
    );
    assert!(!requested_file.exists(), "the selected source must be deleted");
}

/// Regression fence, not the red: the VOLUME delete walker iterates
/// `for source in sources` and falls through to a fresh recursion when
/// `by_path` has no entry for a source, so it was already bound to its request.
/// This pins that it stays that way, and that the binding didn't break the
/// fall-through.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_volume_delete_stays_bound_to_its_own_sources() {
    let volume_id = unique("vol");
    let volume = Arc::new(InMemoryVolume::new("binding-vol"));
    volume
        .create_file(app_path!("/requested.txt"), b"requested")
        .await
        .expect("seed requested file");
    volume
        .create_file(app_path!("/foreign.txt"), b"foreign")
        .await
        .expect("seed foreign file");
    let engine = TestOperations::new();
    engine
        .volumes()
        .register(&test_volume_id(&volume_id), volume.clone() as Arc<dyn Volume>);

    // A volume-batch-shaped preview of the file the operation was NOT asked
    // to delete.
    let preview_id = unique("vol-preview");
    engine.stores().previews().insert_scan_result(
        preview_id.clone(),
        CachedScanResult::from_volume_batch(
            ScanPreviewPurpose::Delete,
            crate::testing::app_path_bufs(["/foreign.txt"]),
            1,
            7,
            7,
            vec![(
                crate::testing::app_path_buf("/foreign.txt"),
                CopyScanResult {
                    file_count: 1,
                    dir_count: 0,
                    total_bytes: 7,
                    dedup_bytes: 7,
                    top_level_is_directory: false,
                    top_level_modified_at: None,
                    top_level_created_at: None,
                },
            )],
        ),
    );

    let events = Arc::new(CollectorEventSink::new());
    let state = make_state(&engine);
    let config = WriteOperationConfig {
        preview_id: Some(preview_id),
        ..WriteOperationConfig::default()
    };

    let result = delete_volume_files_with_progress_inner(
        volume.clone() as Arc<dyn Volume>,
        &test_volume_id(&volume_id),
        events.as_ref(),
        &OperationId::from_wire(unique("vol-op")),
        &state,
        &[crate::testing::app_path_of("/requested.txt".as_ref())],
        &config,
    )
    .await;

    assert!(result.is_ok(), "the volume delete must succeed: {result:?}");
    assert_eq!(
        read_back(&volume, "/foreign.txt").await.as_deref(),
        Some(&b"foreign"[..]),
        "a preview of another path must never authorize deleting it"
    );
    assert_eq!(
        read_back(&volume, "/requested.txt").await,
        None,
        "the requested path must be deleted"
    );
}

/// The cache's other fence: a preview walked for a COPY lists what a copy would
/// read, which isn't what a delete may remove. A copy's walk that followed a
/// link lists the files behind it, under the link's path, and deleting those
/// paths unlinks the link target's files. The local walker trusts only a
/// preview walked for a delete, and rescans otherwise.
#[test]
fn a_local_delete_never_acts_on_a_preview_walked_for_a_copy() {
    // A link needs Developer Mode or elevation on Windows.
    if cmdr_fs::testing::skip_without_symlinks() {
        return;
    }
    let root = TestDir::new(&unique("local-delete-purpose"));

    let photos = root.join("photos");
    fs::create_dir_all(&photos).expect("create the link target");
    let photo = photos.join("p.jpg");
    fs::write(&photo, b"the only copy").expect("write the photo");

    let selected = root.join("selected");
    fs::create_dir_all(&selected).expect("create the selected dir");
    cmdr_fs::testing::symlink(&photos, selected.join("data")).expect("link into photos");

    // What a walk that followed `data` would have listed.
    let through_link = selected.join("data/p.jpg");
    let engine = TestOperations::new();
    let preview_id = unique("copy-preview");
    engine.stores().previews().insert_scan_result(
        preview_id.clone(),
        local_preview_of(
            ScanPreviewPurpose::Transfer,
            &root,
            std::slice::from_ref(&selected),
            &[std::slice::from_ref(&through_link)],
        ),
    );

    let op_id = unique("op");
    let op = engine.register_state(&op_id, make_state(&engine));
    let config = WriteOperationConfig {
        preview_id: Some(preview_id),
        ..WriteOperationConfig::default()
    };

    let result = delete_files_with_progress_inner(
        &CollectorEventSink::new(),
        &OperationId::from_wire(&op_id),
        op.state(),
        std::slice::from_ref(&selected),
        &config,
    );

    assert!(
        result.is_ok(),
        "the delete of the selected folder must succeed: {result:?}"
    );
    assert_eq!(
        fs::read(&photo).ok().as_deref(),
        Some(&b"the only copy"[..]),
        "a copy's preview must never authorize deleting what a link points at"
    );
    assert!(!selected.exists(), "the selected folder, link and all, is deleted");
}

/// A delete of `walked` that goes with the preview its dialog had, once `then` changed the disk.
fn delete_after_a_preview(
    root: &std::path::Path,
    walked: &PathBuf,
    files: &[PathBuf],
    then: impl FnOnce(),
) -> Result<(), WriteOperationError> {
    let engine = TestOperations::new();
    let preview_id = unique("dialog-preview");
    engine.stores().previews().insert_scan_result(
        preview_id.clone(),
        local_preview_of(ScanPreviewPurpose::Delete, root, std::slice::from_ref(walked), &[files]),
    );
    then();
    let op_id = unique("op");
    let op = engine.register_state(&op_id, make_state(&engine));
    let config = WriteOperationConfig {
        preview_id: Some(preview_id),
        ..WriteOperationConfig::default()
    };
    delete_files_with_progress_inner(
        &CollectorEventSink::new(),
        &OperationId::from_wire(&op_id),
        op.state(),
        std::slice::from_ref(walked),
        &config,
    )
}

/// A folder under `root` holding one file, and that file.
fn folder_with_a_file(root: &std::path::Path, name: &str) -> (PathBuf, PathBuf) {
    let folder = root.join(name);
    fs::create_dir_all(&folder).expect("create the folder");
    let file = folder.join("1.txt");
    fs::write(&file, b"walked").expect("write the file");
    (folder, file)
}

/// "Delete the others" takes what the dialog walked in the others, and nothing else: a file that landed in one of
/// them since stays, with its folder, and the delete says so. Look-alike names and the items left out stay too.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_delete_of_the_others_leaves_what_arrived_since_the_preview() {
    let root = TestDir::new(&unique("others-arrival"));
    let (locked, locked_file) = folder_with_a_file(&root, "photos");
    let (other, other_file) = folder_with_a_file(&root, "photos 2");
    let (_, look_alike) = folder_with_a_file(&root, "photos 22");
    let engine = TestOperations::new();
    let preview = Arc::new(CollectorScanPreviewSink::new());
    let preview_id = unique("dialog-preview");
    let app = |path: &PathBuf| crate::testing::app_path_of(path);
    engine
        .start_scan_preview(
            Arc::clone(&preview) as Arc<_>,
            preview_id.clone(),
            vec![app(&locked), app(&other)],
            cmdr_fs::volume::root_volume_id(),
            50,
            ScanPreviewPurpose::Delete,
            cmdr_fs::os_junk_files::OsJunkFiles::Include,
        )
        .await
        .expect("the preview starts");
    wait_until_async(Duration::from_secs(5), "the preview", || {
        !preview.complete.lock_ignore_poison().is_empty()
    })
    .await;
    let arrived = other.join("arrived.txt");
    fs::write(&arrived, b"nobody saw this one").expect("write the arrival");

    let events = Arc::new(CollectorEventSink::new());
    let config = WriteOperationConfig {
        preview_id: Some(preview_id),
        ..WriteOperationConfig::default()
    };
    engine
        .delete_files_start(
            Arc::clone(&events) as Arc<_>,
            vec![app(&other)],
            config,
            None,
            Initiator::User,
            None,
        )
        .await
        .expect("the delete starts");
    wait_until_async(Duration::from_secs(5), "the delete to settle", || {
        !events.settled.lock_ignore_poison().is_empty()
    })
    .await;

    assert!(arrived.exists(), "the dialog never counted it");
    assert!(!other_file.exists(), "what it counted goes");
    assert!(locked_file.exists() && look_alike.exists());
    let errors = events.errors.lock_ignore_poison();
    let Some(WriteOperationError::FolderStayed { path, holds_items, .. }) = errors.first().map(|event| &event.error)
    else {
        panic!("it says the folder stayed: {errors:?}");
    };
    assert_eq!((path, *holds_items), (&crate::wire_paths::engine_text(&other), true));
    let stopped = errors[0].progress_at_stop.as_ref().expect("how far it got");
    assert_eq!(
        (stopped.files_done, stopped.files_total),
        (1, 1),
        "its own count, not the dialog's"
    );
}

/// The same for a selection of empty folders alone, whose preview lists no file.
#[test]
fn a_file_that_landed_in_a_folder_the_dialog_saw_empty_stays() {
    let root = TestDir::new(&unique("empty-arrival"));
    let empty = root.join("empty");
    fs::create_dir_all(&empty).expect("create the folder");
    let arrived = empty.join("arrived.txt");

    let ended = delete_after_a_preview(&root, &empty, &[], || {
        fs::write(&arrived, b"nobody saw this one").expect("write the arrival")
    });

    assert!(arrived.exists(), "the dialog said the folder was empty");
    assert!(
        matches!(ended, Err(WriteOperationError::FolderStayed { .. })),
        "{ended:?}"
    );
}

/// A walked folder that a link took the place of since: the list's paths now lead into the folder it points to.
#[test]
fn a_folder_replaced_by_a_link_since_the_preview_goes_as_the_link() {
    if cmdr_fs::testing::skip_without_symlinks() {
        return;
    }
    let root = TestDir::new(&unique("link-swap"));
    let (picked, picked_file) = folder_with_a_file(&root, "picked");
    let (elsewhere, precious) = folder_with_a_file(&root, "elsewhere");

    let ended = delete_after_a_preview(&root, &picked, std::slice::from_ref(&picked_file), || {
        fs::remove_dir_all(&picked).expect("take the folder away");
        cmdr_fs::testing::symlink(&elsewhere, &picked).expect("a link in its place");
    });

    assert!(precious.exists(), "never through the link");
    assert!(ended.is_ok(), "{ended:?}");
    assert!(fs::symlink_metadata(&picked).is_err(), "the link itself went");
}
