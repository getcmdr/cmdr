//! A source FOLDER meeting an archive FILE of the same name: the type-crossing
//! clash the file-over-folder direction already guards. The zip can't hold
//! both (every reader drops an entry whose parent is a file), so a folder only
//! lands there when a person answered Overwrite for that clash; a blanket
//! policy skips it, and a skip keeps a move's source.

use super::test_support::*;
use cmdr_operation_log::types::OperationId;

/// Runs a copy/move INTO `archive` of local dir `src_rel` under `policy`,
/// landing at the archive root, and waits for the terminal complete event.
async fn run_into(
    engine: &TestOperations,
    archive: &Path,
    src_root: &Path,
    src_rel: &str,
    policy: ConflictResolution,
    is_move: bool,
) -> Arc<CollectorEventSink> {
    use cmdr_local::LocalVolume;

    let source_volume: Arc<dyn Volume> = Arc::new(LocalVolume::local_folder(
        "src",
        src_root.to_path_buf(),
        crate::host::testing::pane_order_host(),
    ));
    let events = Arc::new(CollectorEventSink::new());
    engine
        .route_archive_copy_into(
            Arc::clone(&events) as Arc<dyn OperationEventSink>,
            source_volume,
            vec![src_root.join(src_rel)],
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
    events
}

async fn wait_complete(events: &CollectorEventSink) -> u64 {
    wait_until_async(Duration::from_secs(5), "the write-complete event", || {
        !events.complete.lock_ignore_poison().is_empty()
    })
    .await;
    events.complete.lock_ignore_poison()[0].files_skipped as u64
}

/// A source folder `notes/` with two files, next to `src_root`.
fn notes_folder(src_root: &Path) {
    std::fs::create_dir_all(src_root.join("notes")).expect("mkdir src");
    std::fs::write(src_root.join("notes/a.txt"), b"aaa").expect("w a");
    std::fs::write(src_root.join("notes/b.txt"), b"bbb").expect("w b");
}

/// Every blanket policy refuses the folder: the archive keeps its file, gains
/// nothing under the file's name, counts the skip, and a move keeps the source.
#[tokio::test]
async fn moving_a_folder_onto_an_archive_file_of_its_name_skips_it_and_keeps_the_source() {
    let engine = TestOperations::new();
    for policy in [
        ConflictResolution::Skip,
        ConflictResolution::Overwrite,
        ConflictResolution::OverwriteSmaller,
        ConflictResolution::OverwriteOlder,
    ] {
        let tmp = tempfile::tempdir().expect("tempdir");
        let archive = tmp.path().join("a.zip");
        write_multi_zip(&archive, &[("notes", b"the file"), ("keep.txt", b"k")]);
        let src_root = tmp.path().join("src");
        notes_folder(&src_root);

        let events = run_into(&engine, &archive, &src_root, "notes", policy, true).await;
        let skipped = wait_complete(&events).await;

        assert_eq!(
            read_entry(&archive, "notes").as_deref(),
            Some(b"the file".as_slice()),
            "{policy:?}"
        );
        for hidden in ["notes/", "notes/a.txt", "notes/b.txt"] {
            assert_eq!(
                read_entry(&archive, hidden),
                None,
                "{policy:?} must not add {hidden} under a file"
            );
        }
        assert!(skipped >= 1, "{policy:?} must count the refused folder as skipped");
        assert!(
            src_root.join("notes/a.txt").exists() && src_root.join("notes/b.txt").exists(),
            "{policy:?}: a move whose folder was refused must keep its source"
        );
    }
}

/// The same clash deep in the moved tree: `deep/x` is a folder in the source and
/// a file in the archive. The rest of the tree lands; `x` and its source stay.
#[tokio::test]
async fn a_nested_folder_meeting_an_archive_file_is_skipped_and_the_rest_lands() {
    let engine = TestOperations::new();
    let tmp = tempfile::tempdir().expect("tempdir");
    let archive = tmp.path().join("a.zip");
    write_multi_zip(&archive, &[("deep/x", b"the file")]);
    let src_root = tmp.path().join("src");
    std::fs::create_dir_all(src_root.join("deep/x/sub")).expect("mkdir src");
    std::fs::write(src_root.join("deep/x/sub/inner.txt"), b"inner").expect("w inner");
    std::fs::write(src_root.join("deep/other.txt"), b"other").expect("w other");

    let events = run_into(
        &engine,
        &archive,
        &src_root,
        "deep",
        ConflictResolution::Overwrite,
        true,
    )
    .await;
    let skipped = wait_complete(&events).await;

    assert_eq!(read_entry(&archive, "deep/x").as_deref(), Some(b"the file".as_slice()));
    assert_eq!(read_entry(&archive, "deep/x/sub/inner.txt"), None);
    assert_eq!(
        read_entry(&archive, "deep/other.txt").as_deref(),
        Some(b"other".as_slice())
    );
    assert!(skipped >= 1, "the refused nested folder counts as skipped");
    assert!(
        src_root.join("deep/x/sub/inner.txt").exists(),
        "a move with a refused folder keeps its source"
    );
}

/// Rename gives the folder a free name, and everything under it follows; the
/// move is clean, so its source goes.
#[tokio::test]
async fn rename_lands_a_folder_beside_an_archive_file_of_its_name() {
    let engine = TestOperations::new();
    let tmp = tempfile::tempdir().expect("tempdir");
    let archive = tmp.path().join("a.zip");
    write_multi_zip(&archive, &[("notes", b"the file")]);
    let src_root = tmp.path().join("src");
    notes_folder(&src_root);

    let events = run_into(&engine, &archive, &src_root, "notes", ConflictResolution::Rename, true).await;
    let skipped = wait_complete(&events).await;

    assert_eq!(read_entry(&archive, "notes").as_deref(), Some(b"the file".as_slice()));
    assert_eq!(
        read_entry(&archive, "notes (1)/a.txt").as_deref(),
        Some(b"aaa".as_slice())
    );
    assert_eq!(
        read_entry(&archive, "notes (1)/b.txt").as_deref(),
        Some(b"bbb".as_slice())
    );
    assert_eq!(skipped, 0);
    wait_until_async(Duration::from_secs(5), "the moved source to go", || {
        !src_root.join("notes").exists()
    })
    .await;
}

/// Stop asks about the folder itself, naming both kinds, and an Overwrite
/// answered there replaces the file with the folder.
#[tokio::test]
async fn stop_prompts_for_the_folder_and_an_answered_overwrite_replaces_the_file() {
    let engine = TestOperations::new();
    let tmp = tempfile::tempdir().expect("tempdir");
    let archive = tmp.path().join("a.zip");
    write_multi_zip(&archive, &[("notes", b"the file")]);
    let src_root = tmp.path().join("src");
    notes_folder(&src_root);

    let events = run_into(&engine, &archive, &src_root, "notes", ConflictResolution::Stop, false).await;
    wait_until_async(Duration::from_secs(5), "the write-conflict event", || {
        !events.conflicts.lock_ignore_poison().is_empty()
    })
    .await;
    let (op_id, conflict_id) = {
        let conflicts = events.conflicts.lock_ignore_poison();
        let conflict = &conflicts[0];
        assert!(conflict.source_is_directory, "the prompt names the incoming folder");
        assert!(!conflict.destination_is_directory, "and the archive file it meets");
        (
            OperationId::from_wire(conflict.operation_id.as_str()),
            conflict.conflict_id,
        )
    };
    engine.resolve_write_conflict(&op_id, conflict_id, ConflictResolution::Overwrite, false);
    let skipped = wait_complete(&events).await;

    assert_eq!(
        events.conflicts.lock_ignore_poison().len(),
        1,
        "one prompt, for the folder"
    );
    assert_eq!(
        read_entry(&archive, "notes"),
        None,
        "the answered Overwrite replaced the file"
    );
    assert_eq!(read_entry(&archive, "notes/a.txt").as_deref(), Some(b"aaa".as_slice()));
    assert_eq!(read_entry(&archive, "notes/b.txt").as_deref(), Some(b"bbb".as_slice()));
    assert_eq!(skipped, 0);
}

/// A MOVE whose folder-over-file clash is answered Overwrite lands the folder
/// in the file's place and then removes the moved source, like any move.
#[tokio::test]
async fn an_answered_overwrite_on_a_move_lands_the_folder_and_removes_the_source() {
    let engine = TestOperations::new();
    let tmp = tempfile::tempdir().expect("tempdir");
    let archive = tmp.path().join("a.zip");
    write_multi_zip(&archive, &[("notes", b"the file"), ("keep.txt", b"k")]);
    let src_root = tmp.path().join("src");
    notes_folder(&src_root);

    let events = run_into(&engine, &archive, &src_root, "notes", ConflictResolution::Stop, true).await;
    wait_until_async(Duration::from_secs(5), "the write-conflict event", || {
        !events.conflicts.lock_ignore_poison().is_empty()
    })
    .await;
    let (op_id, conflict_id) = {
        let conflicts = events.conflicts.lock_ignore_poison();
        (
            OperationId::from_wire(conflicts[0].operation_id.as_str()),
            conflicts[0].conflict_id,
        )
    };
    engine.resolve_write_conflict(&op_id, conflict_id, ConflictResolution::Overwrite, false);
    assert_eq!(wait_complete(&events).await, 0);

    assert_eq!(read_entry(&archive, "notes"), None, "the file is replaced");
    assert_eq!(read_entry(&archive, "notes/a.txt").as_deref(), Some(b"aaa".as_slice()));
    assert_eq!(read_entry(&archive, "notes/b.txt").as_deref(), Some(b"bbb".as_slice()));
    assert_eq!(read_entry(&archive, "keep.txt").as_deref(), Some(b"k".as_slice()));
    assert!(!src_root.join("notes").exists(), "the move removes what it moved");
}

/// Runs a copy/move INTO `archive` of several local sources under `src_root`,
/// in the order given, landing at the archive root.
async fn run_batch_into(
    engine: &TestOperations,
    archive: &Path,
    src_root: &Path,
    sources: Vec<PathBuf>,
    policy: ConflictResolution,
    is_move: bool,
) -> Arc<CollectorEventSink> {
    use cmdr_local::LocalVolume;

    let source_volume: Arc<dyn Volume> = Arc::new(LocalVolume::local_folder(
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
    events
}

/// `src/f/notes` is a FILE and `src/d/notes` a FOLDER with two files: one name,
/// two kinds, both new to the archive.
fn a_file_and_a_folder_named_notes(src_root: &Path) {
    std::fs::create_dir_all(src_root.join("f")).expect("mkdir f");
    std::fs::write(src_root.join("f/notes"), b"the file").expect("w file");
    notes_folder(&src_root.join("d"));
}

/// The one pending prompt, its kinds, and the ids to answer it by.
async fn the_prompt(events: &CollectorEventSink) -> (OperationId, ConflictId, bool, bool) {
    wait_until_async(Duration::from_secs(5), "the write-conflict event", || {
        !events.conflicts.lock_ignore_poison().is_empty()
    })
    .await;
    let conflicts = events.conflicts.lock_ignore_poison();
    let conflict = &conflicts[0];
    (
        OperationId::from_wire(conflict.operation_id.as_str()),
        conflict.conflict_id,
        conflict.source_is_directory,
        conflict.destination_is_directory,
    )
}

/// ❗ #591: a file and a folder of one name in ONE batch get the folder-vs-file
/// question the rest of the app asks, naming the folder arriving and the file
/// the batch already put there, ❌ not a file-vs-file prompt or the mutator's
/// `ArchiveEntryUnderFile` backstop. Skip keeps the file and the folder's
/// source.
#[tokio::test]
async fn a_folder_meeting_a_file_of_its_name_earlier_in_the_batch_asks_folder_vs_file() {
    let engine = TestOperations::new();
    let tmp = tempfile::tempdir().expect("tempdir");
    let archive = tmp.path().join("a.zip");
    write_multi_zip(&archive, &[("keep.txt", b"k")]);
    let src_root = tmp.path().join("src");
    a_file_and_a_folder_named_notes(&src_root);

    let events = run_batch_into(
        &engine,
        &archive,
        &src_root,
        vec![src_root.join("f/notes"), src_root.join("d/notes")],
        ConflictResolution::Stop,
        true,
    )
    .await;
    let (op_id, conflict_id, source_is_directory, destination_is_directory) = the_prompt(&events).await;
    assert!(source_is_directory, "the prompt names the incoming folder");
    assert!(!destination_is_directory, "and the file this batch put at its name");
    engine.resolve_write_conflict(&op_id, conflict_id, ConflictResolution::Skip, false);
    let skipped = wait_complete(&events).await;

    assert!(events.errors.lock_ignore_poison().is_empty(), "no backstop refusal");
    assert_eq!(read_entry(&archive, "notes").as_deref(), Some(b"the file".as_slice()));
    assert_eq!(read_entry(&archive, "notes/a.txt"), None);
    assert!(skipped >= 1, "the skipped folder counts");
    assert!(
        src_root.join("d/notes/a.txt").exists(),
        "a skip keeps the folder's source"
    );
}

/// The other order: the folder came first, so the FILE meets a folder. The
/// prompt says so, and an answered Overwrite lands the file in the folder's
/// place. The folder never reaches the zip, so it counts as skipped, and the
/// move keeps every source.
#[tokio::test]
async fn a_file_meeting_a_folder_of_its_name_earlier_in_the_batch_asks_file_vs_folder() {
    let engine = TestOperations::new();
    let tmp = tempfile::tempdir().expect("tempdir");
    let archive = tmp.path().join("a.zip");
    write_multi_zip(&archive, &[("keep.txt", b"k")]);
    let src_root = tmp.path().join("src");
    a_file_and_a_folder_named_notes(&src_root);

    let events = run_batch_into(
        &engine,
        &archive,
        &src_root,
        vec![src_root.join("d/notes"), src_root.join("f/notes")],
        ConflictResolution::Stop,
        true,
    )
    .await;
    let (op_id, conflict_id, source_is_directory, destination_is_directory) = the_prompt(&events).await;
    assert!(!source_is_directory, "the prompt names the incoming file");
    assert!(destination_is_directory, "and the folder this batch put at its name");
    engine.resolve_write_conflict(&op_id, conflict_id, ConflictResolution::Overwrite, false);
    let skipped = wait_complete(&events).await;

    assert!(events.errors.lock_ignore_poison().is_empty(), "no backstop refusal");
    assert_eq!(read_entry(&archive, "notes").as_deref(), Some(b"the file".as_slice()));
    assert_eq!(read_entry(&archive, "notes/a.txt"), None);
    assert_eq!(read_entry(&archive, "notes/"), None);
    assert!(skipped >= 1, "the folder the file replaced never reached the zip");
    assert!(src_root.join("d/notes/a.txt").exists(), "so the move keeps its source");
    assert!(src_root.join("f/notes").exists(), "and, with a skip, every source");
}

/// A blanket Skip never crosses types: the file lands, the folder is skipped,
/// and the move keeps the folder's source. No prompt, no refusal.
#[tokio::test]
async fn a_blanket_skip_lands_the_file_and_skips_the_folder_of_its_name() {
    let engine = TestOperations::new();
    let tmp = tempfile::tempdir().expect("tempdir");
    let archive = tmp.path().join("a.zip");
    write_multi_zip(&archive, &[("keep.txt", b"k")]);
    let src_root = tmp.path().join("src");
    a_file_and_a_folder_named_notes(&src_root);

    let events = run_batch_into(
        &engine,
        &archive,
        &src_root,
        vec![src_root.join("f/notes"), src_root.join("d/notes")],
        ConflictResolution::Skip,
        true,
    )
    .await;
    let skipped = wait_complete(&events).await;

    assert!(events.errors.lock_ignore_poison().is_empty(), "no backstop refusal");
    assert!(events.conflicts.lock_ignore_poison().is_empty(), "and no prompt");
    assert_eq!(read_entry(&archive, "notes").as_deref(), Some(b"the file".as_slice()));
    assert_eq!(read_entry(&archive, "notes/a.txt"), None);
    assert!(skipped >= 1);
    assert!(
        src_root.join("d/notes/a.txt").exists(),
        "the skipped folder's source stays"
    );
}

/// Two FILES of one name in one batch under a blanket Overwrite: the later
/// one wins, as on a disk, ❌ never two entries at one name (which the zip
/// writer refuses mid-edit). The earlier one never reaches the zip, so it
/// counts as skipped and the move keeps it.
#[tokio::test]
async fn two_files_of_one_name_in_one_batch_overwrite_to_the_later_one() {
    let engine = TestOperations::new();
    let tmp = tempfile::tempdir().expect("tempdir");
    let archive = tmp.path().join("a.zip");
    write_multi_zip(&archive, &[("keep.txt", b"k")]);
    let src_root = tmp.path().join("src");
    for (dir, bytes) in [("one", b"first".as_slice()), ("two", b"second".as_slice())] {
        std::fs::create_dir_all(src_root.join(dir)).expect("mkdir");
        std::fs::write(src_root.join(dir).join("notes.txt"), bytes).expect("w");
    }

    let events = run_batch_into(
        &engine,
        &archive,
        &src_root,
        vec![src_root.join("one/notes.txt"), src_root.join("two/notes.txt")],
        ConflictResolution::Overwrite,
        true,
    )
    .await;
    let skipped = wait_complete(&events).await;

    assert!(
        events.errors.lock_ignore_poison().is_empty(),
        "no duplicate-name failure"
    );
    assert_eq!(read_entry(&archive, "notes.txt").as_deref(), Some(b"second".as_slice()));
    assert_eq!(skipped, 1, "the replaced earlier file");
    assert!(
        src_root.join("one/notes.txt").exists(),
        "the move keeps what never landed"
    );
}

/// The archive's `notes` is a FILE with an entry stored under it, which every
/// reader hides (a hand-made or damaged zip).
fn an_archive_file_hiding_an_entry(archive: &Path) {
    write_multi_zip(
        archive,
        &[
            ("notes", b"the file"),
            ("notes/hidden.txt", b"hidden"),
            ("keep.txt", b"k"),
        ],
    );
}

/// Answers the next prompt, the `nth` (from 0) this op raised.
async fn answer_prompt(engine: &TestOperations, events: &CollectorEventSink, nth: usize, answer: ConflictResolution) {
    wait_until_async(Duration::from_secs(5), "the next write-conflict event", || {
        events.conflicts.lock_ignore_poison().len() > nth
    })
    .await;
    let (op_id, conflict_id) = {
        let conflicts = events.conflicts.lock_ignore_poison();
        (
            OperationId::from_wire(conflicts[nth].operation_id.as_str()),
            conflicts[nth].conflict_id,
        )
    };
    engine.resolve_write_conflict(&op_id, conflict_id, answer, false);
}

/// ❗ #591: a folder answered Overwrite onto an archive FILE takes that file,
/// ❌ never the entry hidden under it: it surfaces in the folder, beside what
/// the folder brought.
#[tokio::test]
async fn a_folder_replacing_an_archive_file_keeps_what_was_hidden_under_it() {
    let engine = TestOperations::new();
    let tmp = tempfile::tempdir().expect("tempdir");
    let archive = tmp.path().join("a.zip");
    an_archive_file_hiding_an_entry(&archive);
    let src_root = tmp.path().join("src");
    notes_folder(&src_root);

    let events = run_into(&engine, &archive, &src_root, "notes", ConflictResolution::Stop, false).await;
    answer_prompt(&engine, &events, 0, ConflictResolution::Overwrite).await;
    assert_eq!(wait_complete(&events).await, 0);

    assert_eq!(read_entry(&archive, "notes"), None, "the file is replaced");
    assert_eq!(
        read_entry(&archive, "notes/hidden.txt").as_deref(),
        Some(b"hidden".as_slice()),
        "❗ what it hid is kept"
    );
    assert_eq!(read_entry(&archive, "notes/a.txt").as_deref(), Some(b"aaa".as_slice()));
    assert_eq!(read_entry(&archive, "keep.txt").as_deref(), Some(b"k".as_slice()));
}

/// What surfaces is an ordinary entry of the folder now: the folder's own file
/// of that name meets it as a file clash, asked like any other, ❌ never two
/// entries at one name.
#[tokio::test]
async fn an_entry_surfacing_under_a_replaced_file_meets_the_folders_own_as_a_clash() {
    let engine = TestOperations::new();
    let tmp = tempfile::tempdir().expect("tempdir");
    let archive = tmp.path().join("a.zip");
    an_archive_file_hiding_an_entry(&archive);
    let src_root = tmp.path().join("src");
    notes_folder(&src_root);
    std::fs::write(src_root.join("notes/hidden.txt"), b"brought along").expect("w hidden");

    let events = run_into(&engine, &archive, &src_root, "notes", ConflictResolution::Stop, false).await;
    answer_prompt(&engine, &events, 0, ConflictResolution::Overwrite).await;
    answer_prompt(&engine, &events, 1, ConflictResolution::Skip).await;
    let skipped = wait_complete(&events).await;

    {
        let conflicts = events.conflicts.lock_ignore_poison();
        assert_eq!(conflicts.len(), 2, "the folder, then the surfaced file");
        assert!(!conflicts[1].source_is_directory && !conflicts[1].destination_is_directory);
    }
    assert!(
        events.errors.lock_ignore_poison().is_empty(),
        "no duplicate-name failure"
    );
    assert_eq!(skipped, 1);
    assert_eq!(
        read_entry(&archive, "notes/hidden.txt").as_deref(),
        Some(b"hidden".as_slice()),
        "the skip kept what was there"
    );
    assert_eq!(read_entry(&archive, "notes/a.txt").as_deref(), Some(b"aaa".as_slice()));
}

/// A FILE replacing the file keeps the hidden entry too, exactly as hidden as
/// it was: nothing is deleted that nobody saw.
#[tokio::test]
async fn a_file_replacing_an_archive_file_keeps_what_was_hidden_under_it() {
    let engine = TestOperations::new();
    let tmp = tempfile::tempdir().expect("tempdir");
    let archive = tmp.path().join("a.zip");
    an_archive_file_hiding_an_entry(&archive);
    let src_root = tmp.path().join("src");
    std::fs::create_dir_all(&src_root).expect("mkdir src");
    std::fs::write(src_root.join("notes"), b"new notes").expect("w notes");

    let events = run_into(
        &engine,
        &archive,
        &src_root,
        "notes",
        ConflictResolution::Overwrite,
        false,
    )
    .await;
    assert_eq!(wait_complete(&events).await, 0);

    assert_eq!(read_entry(&archive, "notes").as_deref(), Some(b"new notes".as_slice()));
    assert_eq!(
        read_entry(&archive, "notes/hidden.txt").as_deref(),
        Some(b"hidden".as_slice()),
        "❗ the hidden entry stays"
    );
}
