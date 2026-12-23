//! Interactive in-archive conflict prompts (the Stop policy): a file collision
//! emits a `write-conflict` and blocks on the user's answer, the `ApplyToAll`
//! latch suppresses repeats, a cancel mid-prompt leaves the archive intact, and
//! dir-vs-dir merges without prompting.

use super::test_support::*;
use crate::host::SinkDecorator;
use crate::types::TransferWaitReason;
use cmdr_operation_log::types::OperationId;

/// The clash the operation is parked on, read off the `write-conflict` event a
/// surface just observed. Answering names it, exactly as the frontend does.
fn pending_clash(events: &CollectorEventSink) -> ConflictId {
    events
        .conflicts
        .lock_ignore_poison()
        .last()
        .expect("a write-conflict was observed before answering it")
        .conflict_id
}

/// Starts an interactive (Stop-policy) copy INTO `archive` of local dir `src_rel`
/// (relative to `src_root`), landing at the archive root. Returns the collector +
/// the operation id (for `resolve_write_conflict`).
async fn start_interactive_copy_into(
    engine: &TestOperations,
    archive: &Path,
    src_root: &Path,
    src_rel: &str,
) -> (Arc<CollectorEventSink>, OperationId) {
    use cmdr_local::LocalVolume;

    let source_volume: Arc<dyn Volume> = Arc::new(LocalVolume::local_folder(
        "src",
        src_root.to_path_buf(),
        crate::host::testing::pane_order_host(),
    ));
    let events = Arc::new(CollectorEventSink::new());
    let start = engine
        .route_archive_copy_into(
            Arc::clone(&events) as Arc<dyn OperationEventSink>,
            source_volume,
            vec![src_root.join(src_rel)],
            archive.to_path_buf(),
            unique_lane_id(),
            ConflictResolution::Stop,
            0,
            false,
            None,
            None,
        )
        .await
        .expect("start interactive copy-into");
    (events, OperationId::from_wire(start.operation_id))
}

#[tokio::test]
async fn interactive_copy_into_prompts_on_a_file_collision_and_overwrite_replaces() {
    let engine = TestOperations::new();
    let tmp = tempfile::tempdir().expect("tempdir");
    let archive = tmp.path().join("a.zip");
    write_multi_zip(&archive, &[("d/existing.txt", b"OLD")]);

    let src_root = tmp.path().join("src");
    std::fs::create_dir_all(src_root.join("d")).expect("mkdir src");
    std::fs::write(src_root.join("d/existing.txt"), b"NEW").expect("w1");
    std::fs::write(src_root.join("d/fresh.txt"), b"fresh").expect("w2");

    let (events, op_id) = start_interactive_copy_into(&engine, &archive, &src_root, "d").await;

    // The collision fires a prompt; answer Overwrite.
    wait_until_async(Duration::from_secs(5), "the write-conflict event", || {
        !events.conflicts.lock_ignore_poison().is_empty()
    })
    .await;
    // The prompt names the clash as the archive's app path plus the inner names, `/`-joined
    // on every OS (a Windows `Path::join` put a `\` after the archive).
    let destination_path = events.conflicts.lock_ignore_poison()[0].destination_path.clone();
    assert_eq!(
        destination_path,
        format!("{}/d/existing.txt", crate::wire_paths::engine_text(&archive))
    );
    engine.resolve_write_conflict(&op_id, pending_clash(&events), ConflictResolution::Overwrite, false);

    wait_until_async(Duration::from_secs(5), "the write-complete event", || {
        !events.complete.lock_ignore_poison().is_empty()
    })
    .await;
    assert_eq!(
        read_entry(&archive, "d/existing.txt").as_deref(),
        Some(b"NEW".as_slice()),
        "Overwrite must replace the colliding entry"
    );
    assert_eq!(
        read_entry(&archive, "d/fresh.txt").as_deref(),
        Some(b"fresh".as_slice()),
        "the non-colliding file is added"
    );
    // A NON-root parent carries its volume id in the settle event (so the FE can
    // clear that drive's eject guard); a `root` local disk settles with `None`,
    // pinned by `driver_tests` and `move_out_tests`.
    wait_until_async(Duration::from_secs(5), "the write-settled event", || {
        !events.settled.lock_ignore_poison().is_empty()
    })
    .await;
    assert!(
        events.settled.lock_ignore_poison()[0].volume_id.is_some(),
        "a non-root parent archive edit carries its volume id in the settle event"
    );
}

#[tokio::test]
async fn interactive_copy_into_skip_keeps_the_existing_entry() {
    let engine = TestOperations::new();
    let tmp = tempfile::tempdir().expect("tempdir");
    let archive = tmp.path().join("a.zip");
    write_multi_zip(&archive, &[("d/existing.txt", b"OLD")]);

    let src_root = tmp.path().join("src");
    std::fs::create_dir_all(src_root.join("d")).expect("mkdir src");
    std::fs::write(src_root.join("d/existing.txt"), b"NEW").expect("w1");

    let (events, op_id) = start_interactive_copy_into(&engine, &archive, &src_root, "d").await;

    wait_until_async(Duration::from_secs(5), "the write-conflict event", || {
        !events.conflicts.lock_ignore_poison().is_empty()
    })
    .await;
    engine.resolve_write_conflict(&op_id, pending_clash(&events), ConflictResolution::Skip, false);

    wait_until_async(Duration::from_secs(5), "the write-complete event", || {
        !events.complete.lock_ignore_poison().is_empty()
    })
    .await;
    assert_eq!(
        read_entry(&archive, "d/existing.txt").as_deref(),
        Some(b"OLD".as_slice()),
        "Skip must keep the existing entry untouched"
    );
}

#[tokio::test]
async fn interactive_apply_to_all_latches_and_stops_prompting() {
    let engine = TestOperations::new();
    let tmp = tempfile::tempdir().expect("tempdir");
    let archive = tmp.path().join("a.zip");
    write_multi_zip(&archive, &[("d/one.txt", b"OLD1"), ("d/two.txt", b"OLD2")]);

    let src_root = tmp.path().join("src");
    std::fs::create_dir_all(src_root.join("d")).expect("mkdir src");
    std::fs::write(src_root.join("d/one.txt"), b"NEW1").expect("w1");
    std::fs::write(src_root.join("d/two.txt"), b"NEW2").expect("w2");

    let (events, op_id) = start_interactive_copy_into(&engine, &archive, &src_root, "d").await;

    // Answer the FIRST prompt with Skip + apply-to-all; the second collision must
    // be resolved from the latch WITHOUT a second prompt.
    wait_until_async(Duration::from_secs(5), "the write-conflict event", || {
        !events.conflicts.lock_ignore_poison().is_empty()
    })
    .await;
    engine.resolve_write_conflict(&op_id, pending_clash(&events), ConflictResolution::Skip, true);

    wait_until_async(Duration::from_secs(5), "the write-complete event", || {
        !events.complete.lock_ignore_poison().is_empty()
    })
    .await;
    assert_eq!(
        events.conflicts.lock_ignore_poison().len(),
        1,
        "apply-to-all must suppress the second prompt"
    );
    // Both colliding entries kept their OLD bytes (Skip-all).
    assert_eq!(read_entry(&archive, "d/one.txt").as_deref(), Some(b"OLD1".as_slice()));
    assert_eq!(read_entry(&archive, "d/two.txt").as_deref(), Some(b"OLD2".as_slice()));
}

#[tokio::test]
async fn interactive_cancel_during_a_prompt_leaves_the_archive_intact() {
    let engine = TestOperations::new();
    let tmp = tempfile::tempdir().expect("tempdir");
    let archive = tmp.path().join("a.zip");
    write_multi_zip(&archive, &[("d/existing.txt", b"OLD")]);

    let src_root = tmp.path().join("src");
    std::fs::create_dir_all(src_root.join("d")).expect("mkdir src");
    std::fs::write(src_root.join("d/existing.txt"), b"NEW").expect("w1");
    std::fs::write(src_root.join("d/fresh.txt"), b"fresh").expect("w2");

    let (events, op_id) = start_interactive_copy_into(&engine, &archive, &src_root, "d").await;

    wait_until_async(Duration::from_secs(5), "the write-conflict event", || {
        !events.conflicts.lock_ignore_poison().is_empty()
    })
    .await;
    // Cancel while the prompt is pending: the planner's recv unblocks with an
    // error, the mutator never runs, and the archive is untouched.
    engine.cancel_write_operation(&op_id, false);

    wait_until_async(Duration::from_secs(5), "the write-cancelled event", || {
        !events.cancelled.lock_ignore_poison().is_empty()
    })
    .await;
    assert_eq!(
        read_entry(&archive, "d/existing.txt").as_deref(),
        Some(b"OLD".as_slice()),
        "cancel must leave the existing entry untouched"
    );
    assert!(
        read_entry(&archive, "d/fresh.txt").is_none(),
        "cancel before commit must add nothing"
    );
    assert!(
        events.complete.lock_ignore_poison().is_empty(),
        "no write-complete on cancel"
    );
}

#[tokio::test]
async fn interactive_conflict_event_carries_both_sides_metadata() {
    let engine = TestOperations::new();
    let tmp = tempfile::tempdir().expect("tempdir");
    let archive = tmp.path().join("a.zip");
    write_multi_zip(&archive, &[("d/existing.txt", b"OLDDD")]); // 5 bytes

    let src_root = tmp.path().join("src");
    std::fs::create_dir_all(src_root.join("d")).expect("mkdir src");
    std::fs::write(src_root.join("d/existing.txt"), b"NN").expect("w1"); // 2 bytes

    let (events, op_id) = start_interactive_copy_into(&engine, &archive, &src_root, "d").await;

    wait_until_async(Duration::from_secs(5), "the write-conflict event", || {
        !events.conflicts.lock_ignore_poison().is_empty()
    })
    .await;
    {
        let conflicts = events.conflicts.lock_ignore_poison();
        let ev = &conflicts[0];
        assert_eq!(
            ev.source_size,
            Some(crate::types::KnownSize::Exact { bytes: 2 }),
            "source size = incoming file length"
        );
        assert_eq!(
            ev.destination_size,
            Some(crate::types::KnownSize::Exact { bytes: 5 }),
            "destination size = archive entry length"
        );
        assert_eq!(ev.size_difference, Some(3), "size_difference = dest - source (5 - 2)");
        assert!(!ev.source_is_directory, "the incoming side is a file");
        assert!(
            !ev.destination_is_directory,
            "the colliding archive entry is a file, not a folder"
        );
    }
    engine.resolve_write_conflict(&op_id, pending_clash(&events), ConflictResolution::Skip, false);
    wait_until_async(Duration::from_secs(5), "the write-complete event", || {
        !events.complete.lock_ignore_poison().is_empty()
    })
    .await;
}

#[tokio::test]
async fn interactive_move_into_with_a_skipped_collision_keeps_the_source() {
    use cmdr_local::LocalVolume;

    let engine = TestOperations::new();
    let tmp = tempfile::tempdir().expect("tempdir");
    let archive = tmp.path().join("a.zip");
    write_multi_zip(&archive, &[("d/a.txt", b"OLD")]);
    let src_root = tmp.path().join("src");
    std::fs::create_dir_all(src_root.join("d")).expect("mkdir src");
    std::fs::write(src_root.join("d/a.txt"), b"NEW").expect("w1"); // collides
    std::fs::write(src_root.join("d/b.txt"), b"bbb").expect("w2"); // lands

    let source_volume: Arc<dyn Volume> = Arc::new(LocalVolume::local_folder(
        "src",
        src_root.to_path_buf(),
        crate::host::testing::pane_order_host(),
    ));
    let events = Arc::new(CollectorEventSink::new());
    let start = engine
        .route_archive_copy_into(
            Arc::clone(&events) as Arc<dyn OperationEventSink>,
            source_volume,
            vec![src_root.join("d")],
            archive.clone(),
            unique_lane_id(),
            ConflictResolution::Stop,
            0,
            true, // is_move
            None,
            None,
        )
        .await
        .expect("start interactive move-into");

    wait_until_async(Duration::from_secs(5), "the write-conflict event", || {
        !events.conflicts.lock_ignore_poison().is_empty()
    })
    .await;
    engine.resolve_write_conflict(
        &OperationId::from_wire(start.operation_id.as_str()),
        pending_clash(&events),
        ConflictResolution::Skip,
        false,
    );

    wait_until_async(Duration::from_secs(5), "the write-complete event", || {
        !events.complete.lock_ignore_poison().is_empty()
    })
    .await;
    // Something was skipped → the move invariant keeps the source intact.
    assert!(
        src_root.join("d/a.txt").exists() && src_root.join("d/b.txt").exists(),
        "an interactive move with a skipped collision must NOT delete the source"
    );
}

#[tokio::test]
async fn interactive_dir_vs_dir_merges_without_prompting() {
    let engine = TestOperations::new();
    let tmp = tempfile::tempdir().expect("tempdir");
    let archive = tmp.path().join("a.zip");
    // The archive already holds directory `d` (implied by `d/keep.txt`).
    write_multi_zip(&archive, &[("d/keep.txt", b"keep")]);

    let src_root = tmp.path().join("src");
    std::fs::create_dir_all(src_root.join("d")).expect("mkdir src");
    std::fs::write(src_root.join("d/new.txt"), b"new").expect("w1");

    let (events, _op_id) = start_interactive_copy_into(&engine, &archive, &src_root, "d").await;

    wait_until_async(Duration::from_secs(5), "the write-complete event", || {
        !events.complete.lock_ignore_poison().is_empty()
    })
    .await;
    // The directory collision merged silently — no prompt fired.
    assert!(
        events.conflicts.lock_ignore_poison().is_empty(),
        "dir-vs-dir must merge WITHOUT a conflict prompt"
    );
    assert_eq!(read_entry(&archive, "d/new.txt").as_deref(), Some(b"new".as_slice()));
    assert_eq!(read_entry(&archive, "d/keep.txt").as_deref(), Some(b"keep".as_slice()));
    // Merging into a dir that ALREADY exists in the archive must NOT synthesize a
    // redundant explicit `d/` directory entry (the mkdir guard skips existing dirs).
    let file = std::fs::File::open(&archive).expect("open");
    let mut zip = ZipArchive::new(file).expect("zip");
    assert!(
        zip.by_name("d/").is_err(),
        "a merge into a pre-existing archive dir must not add a redundant explicit dir entry"
    );
}

/// What a window hears around a clash, in order.
#[derive(Debug, Clone, PartialEq)]
enum Heard {
    /// A `write-progress`: its phase, what it says the operation waits on, and its files,
    /// folders, and bytes.
    Progress(WriteOperationPhase, Option<TransferWaitReason>, (usize, usize, u64)),
    Asked,
    Answered,
}

/// Records [`Heard`] in order, over a collector.
struct HeardSink {
    inner: Arc<CollectorEventSink>,
    heard: Mutex<Vec<Heard>>,
}

impl SinkDecorator for HeardSink {
    fn inner(&self) -> &dyn OperationEventSink {
        &*self.inner
    }

    fn emit_progress(&self, event: WriteProgressEvent) {
        self.heard.lock_ignore_poison().push(Heard::Progress(
            event.phase,
            event.activity.as_ref().map(|activity| activity.waiting_on),
            (event.files_done, event.dirs_done, event.bytes_done),
        ));
        self.inner.emit_progress(event);
    }

    fn emit_conflict(&self, event: crate::ArmedConflict) {
        self.heard.lock_ignore_poison().push(Heard::Asked);
        self.inner.emit_conflict(event);
    }

    fn emit_conflict_resolved(&self, event: WriteConflictResolvedEvent) {
        self.heard.lock_ignore_poison().push(Heard::Answered);
        self.inner.emit_conflict_resolved(event);
    }
}

/// ❗ A clash inside a zip tells every window it's waiting for an answer, and that it stopped
/// waiting once it has one, as a clash in any other copy does (#2211). Without the planning
/// walk's own tick there'd be no progress to say it with.
#[tokio::test]
async fn a_clash_in_a_zip_says_it_waits_for_an_answer_and_then_that_it_does_not() {
    use cmdr_local::LocalVolume;

    let engine = TestOperations::new();
    let tmp = tempfile::tempdir().expect("tempdir");
    let archive = tmp.path().join("a.zip");
    write_multi_zip(&archive, &[("d/existing.txt", b"OLD")]);
    let src_root = tmp.path().join("src");
    std::fs::create_dir_all(src_root.join("d")).expect("mkdir src");
    std::fs::write(src_root.join("d/existing.txt"), b"FRESH").expect("write the source");

    let events = Arc::new(CollectorEventSink::new());
    let sink = Arc::new(HeardSink {
        inner: Arc::clone(&events),
        heard: Mutex::new(Vec::new()),
    });
    let start = engine
        .route_archive_copy_into(
            Arc::clone(&sink) as Arc<dyn OperationEventSink>,
            Arc::new(LocalVolume::local_folder(
                "src",
                src_root.clone(),
                crate::host::testing::pane_order_host(),
            )),
            vec![src_root.join("d")],
            archive.clone(),
            unique_lane_id(),
            ConflictResolution::Stop,
            0,
            false,
            None,
            None,
        )
        .await
        .expect("start interactive copy-into");
    let op_id = OperationId::from_wire(start.operation_id);

    wait_until_async(Duration::from_secs(5), "the write-conflict event", || {
        !events.conflicts.lock_ignore_poison().is_empty()
    })
    .await;
    engine.resolve_write_conflict(&op_id, pending_clash(&events), ConflictResolution::Overwrite, false);
    wait_until_async(Duration::from_secs(5), "the write-complete event", || {
        !events.complete.lock_ignore_poison().is_empty()
    })
    .await;

    let heard = sink.heard.lock_ignore_poison().clone();
    let asked = heard.iter().position(|event| *event == Heard::Asked).expect("it asked");
    let answered = heard
        .iter()
        .position(|event| *event == Heard::Answered)
        .expect("it was answered");
    // One file and one folder found, five bytes: the walk's own tally, unmoved by the wait.
    let tally = (1, 1, 5);
    assert_eq!(
        heard[..asked].last(),
        Some(&Heard::Progress(
            WriteOperationPhase::Scanning,
            Some(TransferWaitReason::Conflict),
            tally
        )),
        "the wait goes out before the question: {heard:?}"
    );
    assert_eq!(
        heard[asked + 1..answered],
        [Heard::Progress(WriteOperationPhase::Scanning, None, tally)],
        "and the answer ends it: {heard:?}"
    );
    assert!(
        heard[answered..]
            .iter()
            .all(|event| !matches!(event, Heard::Progress(_, Some(_), _))),
        "nothing after the answer says it still waits: {heard:?}"
    );
}
