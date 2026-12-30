//! A drive that can't hold extra data streams (#1841): what the completion says, what the dialog
//! hears before anything moves, and that a drive which keeps them says nothing. No test may mount
//! a FAT stick, so `drop_all_for_test` plays one: the copy itself then runs on NTFS, and the count
//! is off the source either way.

use cmdr_fs::volume::{Volume, VolumeId, root_volume_id};
use cmdr_operation_log::types::OperationId;
use std::fs;
use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::testing::{TestDir, test_volume_id};

use super::*;
use crate::event_sinks::CollectorEventSink;
use crate::state::WriteOperationState;
use crate::testing::TestOperations;
use crate::transfer::copy::copy_files_with_progress_inner;
use crate::types::WriteOperationConfig;

/// A drive that keeps streams, or that can't say (every macOS and Linux one), drops none.
#[test]
fn a_drive_that_doesnt_say_it_drops_streams_drops_none() {
    let dir = TestDir::new("stream_losses_volume");
    let streams = DestinationStreams::default();
    assert!(!streams.drops_at(&dir.join("to come").join("a.txt")));
}

/// An ordinary copy onto a stick holds nothing to lose, so it says nothing.
#[test]
fn a_copy_of_plain_files_onto_a_drive_without_streams_says_nothing() {
    let dir = TestDir::new("stream_losses_plain");
    let (src, dst) = (dir.join("src"), dir.join("dst"));
    fs::create_dir_all(src.join("sub")).expect("a tree");
    fs::write(src.join("sub").join("a.txt"), "a").expect("a file");
    fs::create_dir(&dst).expect("dst");
    let engine = TestOperations::new();
    let state = engine.new_operation_state(Duration::ZERO);
    state.destination_streams.drop_all_for_test();
    let sink = CollectorEventSink::new();

    copy_files_with_progress_inner(
        &sink,
        &OperationId::from_wire("op-plain"),
        &Arc::new(state),
        &[src],
        &dst,
        &WriteOperationConfig::default(),
    )
    .expect("the copy");

    let completions = sink.complete.lock().expect("the completions");
    assert_eq!(completions.len(), 1);
    assert_eq!(completions[0].metadata_left_behind, None);
}

/// Moves `sources` into `dst` through the staging engine, as a move to another drive runs.
fn move_to(
    state: &Arc<WriteOperationState>,
    sources: &[PathBuf],
    dst: &Path,
    warned: bool,
) -> crate::types::WriteCompleteEvent {
    let sink = CollectorEventSink::new();
    let config = WriteOperationConfig {
        warned_of_lost_streams: warned,
        ..WriteOperationConfig::default()
    };
    crate::transfer::move_op::test_support::run_local_move_engine(
        true,
        &sink,
        "op-streams",
        state,
        sources,
        dst,
        &config,
    )
    .expect("the move");
    let completions = sink.complete.lock().expect("the completions");
    assert_eq!(completions.len(), 1, "one completion");
    completions[0].clone()
}

/// What each item says it holds, by its name: some hold streams, and one won't say.
fn pretended_streams(item: &Path) -> io::Result<bool> {
    let name = item.file_name().unwrap_or_default().to_string_lossy();
    if name.contains("silent") {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(name.contains("tagged"))
}

/// Everything arrives on a drive without streams either way. Unless the person was told what a move
/// loses there, the originals that would lose it stay, and so does one that couldn't say (#2325).
#[test]
fn an_original_that_would_lose_streams_goes_only_after_a_warning() {
    for warned in [false, true] {
        let dir = TestDir::new("stream_losses_warned");
        let (src, dst) = (dir.join("src"), dir.join("dst"));
        let work = src.join("work");
        fs::create_dir_all(work.join("tagged folder").join("tagged and full")).expect("a tree");
        for name in ["tagged.txt", "silent.txt", "plain.txt"] {
            fs::write(work.join(name), name).expect("a file");
        }
        fs::write(work.join("tagged folder").join("plain.txt"), "plain").expect("a file");
        let full = work.join("tagged folder").join("tagged and full");
        fs::write(full.join("tagged.txt"), "tagged").expect("a file");
        for name in ["picked and tagged.txt", "picked.txt"] {
            fs::write(src.join(name), name).expect("a file");
        }
        fs::create_dir(src.join("tagged and empty")).expect("a folder");
        fs::create_dir(&dst).expect("dst");
        let engine = TestOperations::new();
        let state = Arc::new(engine.new_operation_state(Duration::ZERO));
        state.destination_streams.drop_all_for_test();
        state.destination_streams.pretend_for_test(pretended_streams);

        let picks = ["work", "picked and tagged.txt", "picked.txt", "tagged and empty"].map(|name| src.join(name));
        let done = move_to(&state, &picks, &dst, warned);

        for arrived in [
            "work/tagged.txt",
            "work/silent.txt",
            "work/plain.txt",
            "work/tagged folder/plain.txt",
            "work/tagged folder/tagged and full/tagged.txt",
            "picked and tagged.txt",
            "picked.txt",
            "tagged and empty",
        ] {
            assert!(dst.join(arrived).exists(), "warned: {warned}, must arrive: {arrived}");
        }
        for gone in ["work/plain.txt", "work/tagged folder/plain.txt", "picked.txt"] {
            assert!(!src.join(gone).exists(), "warned: {warned}, must go: {gone}");
        }
        for would_lose in [
            "work/tagged.txt",
            "work/silent.txt",
            "work/tagged folder/tagged and full/tagged.txt",
            "picked and tagged.txt",
            "tagged and empty",
        ] {
            assert_eq!(src.join(would_lose).exists(), !warned, "warned: {warned}, {would_lose}");
        }
        let left = done.appeared_during_move.map(|left| {
            assert_eq!((left.item_count, left.changed_count, left.not_held_count), (0, 0, 0));
            (left.streams_kept_count, left.folder_name, left.folder_count)
        });
        // The folders that stay for what's in them aren't counted beside it.
        let kept = Some((5, "work".to_string(), 3));
        assert_eq!(left, if warned { None } else { kept });
    }
}

/// A drive that keeps streams still gets none of a file `CopyFileExW` couldn't copy there: the
/// plain copy that stands in for it carries the file's own bytes alone, and no dialog can have
/// said so before.
#[test]
fn an_original_copied_without_its_streams_stays_on_a_drive_that_keeps_them_too() {
    let dir = TestDir::new("stream_losses_plain_copy");
    let (src, dst) = (dir.join("src"), dir.join("dst"));
    fs::create_dir(&src).expect("src");
    fs::create_dir(&dst).expect("dst");
    let picks = ["tagged and whole.txt", "tagged.txt", "plain.txt"].map(|name| src.join(name));
    for pick in &picks {
        fs::write(pick, "same").expect("a file");
    }
    let engine = TestOperations::new();
    let state = Arc::new(engine.new_operation_state(Duration::ZERO));
    state.destination_streams.keep_all_for_test();
    state.destination_streams.pretend_for_test(pretended_streams);
    for copied_plainly in &picks[1..] {
        state.destination_streams.note_copied_without(copied_plainly);
    }

    let done = move_to(&state, &picks, &dst, false);

    assert_eq!(picks.each_ref().map(|pick| pick.exists()), [false, true, false]);
    assert_eq!(done.appeared_during_move.map(|left| left.streams_kept_count), Some(1));
}

/// A Cancel counts every original that's still in its place: the ones the sweep never reached,
/// and the ones it went past because they stay for their streams or because they changed.
#[test]
fn a_cancel_counts_the_originals_that_stay_for_their_streams() {
    use crate::event_sinks::OperationEventSink;
    use crate::types::*;

    /// Cancels at the first original that goes.
    struct CancelAtTheFirstRemoval {
        inner: CollectorEventSink,
        state: Arc<WriteOperationState>,
    }
    impl OperationEventSink for CancelAtTheFirstRemoval {
        fn emit_source_item_done(&self, event: WriteSourceItemDoneEvent) {
            if event.source_removed {
                self.state.intent().set_for_test(crate::OperationIntent::Stopped);
            }
        }
        fn emit_cancelled(&self, event: WriteCancelledEvent) {
            self.inner.emit_cancelled(event);
        }
        fn emit_settled(&self, _event: WriteSettledEvent) {}
        fn emit_complete(&self, _event: WriteCompleteEvent) {}
        fn emit_progress(&self, _event: WriteProgressEvent) {}
        fn emit_error(&self, _event: WriteErrorEvent) {}
        fn emit_conflict(&self, _event: crate::ArmedConflict) {}
        fn emit_conflict_resolved(&self, _event: WriteConflictResolvedEvent) {}
        fn emit_scan_progress(&self, _event: ScanProgressEvent) {}
        fn emit_scan_conflict(&self, _conflict: ConflictInfo) {}
        fn emit_dry_run_complete(&self, _result: DryRunResult) {}
    }

    let dir = TestDir::new("stream_losses_cancel");
    let (src, dst) = (dir.join("src"), dir.join("dst"));
    fs::create_dir(&src).expect("src");
    fs::create_dir(&dst).expect("dst");
    let picks = ["tagged.txt", "goes.txt", "never reached.txt"].map(|name| src.join(name));
    for pick in &picks {
        fs::write(pick, "same").expect("a file");
    }
    let engine = TestOperations::new();
    let state = Arc::new(engine.new_operation_state(Duration::ZERO));
    state.destination_streams.drop_all_for_test();
    state.destination_streams.pretend_for_test(pretended_streams);
    let sink = CancelAtTheFirstRemoval {
        inner: CollectorEventSink::new(),
        state: Arc::clone(&state),
    };

    let ended = crate::transfer::move_op::test_support::run_local_move_engine(
        true,
        &sink,
        "op-streams-cancel",
        &state,
        &picks,
        &dst,
        &WriteOperationConfig::default(),
    );

    assert!(matches!(ended, Err(WriteOperationError::Cancelled { .. })), "{ended:?}");
    assert_eq!(picks.each_ref().map(|pick| pick.exists()), [true, false, true]);
    let cancelled = sink.inner.cancelled.lock().expect("the cancels");
    assert_eq!(
        cancelled[0].rollback.originals_still_in_place.map(|kept| kept.count),
        Some(2)
    );
}

/// The folder itself is what would lose something: its files go, and it stays with its junk.
#[test]
fn a_folder_that_would_lose_its_own_streams_stays_without_its_files() {
    let dir = TestDir::new("stream_losses_folder");
    let (tagged, dst) = (dir.join("src").join("tagged"), dir.join("dst"));
    fs::create_dir_all(&tagged).expect("a folder");
    fs::write(tagged.join("plain.txt"), "plain").expect("a file");
    fs::write(tagged.join(".DS_Store"), "junk").expect("a file");
    fs::create_dir(&dst).expect("dst");
    let engine = TestOperations::new();
    let state = engine
        .new_operation_state(Duration::ZERO)
        .leaving_out(cmdr_fs::os_junk_files::OsJunkFiles::Skip);
    let state = Arc::new(state);
    state.destination_streams.drop_all_for_test();
    state.destination_streams.pretend_for_test(pretended_streams);

    let done = move_to(&state, std::slice::from_ref(&tagged), &dst, false);

    assert!(tagged.join(".DS_Store").exists() && !tagged.join("plain.txt").exists());
    let left = done.appeared_during_move.expect("what stayed is news");
    assert_eq!((left.streams_kept_count, left.folder_name.as_str()), (1, "tagged"));
}

/// The dialog's question ends when its preview goes, and one for no preview finds nothing.
#[test]
fn a_preview_that_is_gone_holds_no_stream() {
    let engine = TestOperations::new();
    assert_eq!(engine.stream_in_preview("nobody's preview", Dropped::All), None);
    let dir = TestDir::new("stream_losses_gone");
    fs::write(dir.join("a.txt"), "a").expect("a file");
    engine.register_local_root();
    assert_eq!(
        engine.find_stream_left_behind(
            "nobody's preview",
            &root_volume_id(),
            &crate::testing::app_path_of(&dir)
        ),
        None
    );
}

/// A server, a phone, or a bucket gets no other program's streams, whatever it could store, while the
/// attributes go along. A move into an archive keeps the originals whatever anyone was told, so the
/// line about a loss isn't for one.
#[test]
fn a_transfer_off_this_computer_leaves_other_programs_streams_behind() {
    use cmdr_fs::metadata::MetadataCaps;
    use cmdr_fs::volume::InMemoryVolume;

    let engine = TestOperations::new();
    for caps in [MetadataCaps::NONE, MetadataCaps::ALL] {
        let server = InMemoryVolume::new("Server").with_metadata_caps(caps);
        engine
            .volumes()
            .register(&test_volume_id("server"), Arc::new(server) as Arc<dyn Volume>);
        let at = |dir: &str| engine.dropped_at(&test_volume_id("server"), &crate::testing::app_path_buf(dir));
        assert_eq!(at("/docs"), Some(Dropped::OtherPrograms));
        assert_eq!(at("/docs/old.zip/inner"), None);
    }
    let nowhere = engine.dropped_at(&test_volume_id("gone"), &crate::testing::app_path_buf("/docs"));
    assert_eq!(nowhere, None);
}

/// One scan is asked about two destinations, and what a stick drops isn't what a server doesn't get.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_scan_keeps_one_answer_per_kind_of_loss() {
    let dir = TestDir::new("stream_losses_two_kinds");
    fs::write(dir.join("a.txt"), "a").expect("a file");
    let engine = TestOperations::new();
    engine.register_local_root();
    let preview = finished_scan(&engine, &test_volume_id("root"), &dir.join("a.txt")).await;
    let look = |dropped, holds: bool| engine.first_in_preview(&preview, dropped, |_| holds);
    assert_eq!(look(Dropped::All, true).as_deref(), Some("a.txt"));
    assert_eq!(look(Dropped::OtherPrograms, false), None);
    assert_eq!(look(Dropped::All, false).as_deref(), Some("a.txt"), "kept");
}

/// A transfer's finished scan of `source` on `volume_id`.
async fn finished_scan(engine: &TestOperations, volume_id: &VolumeId, source: &Path) -> String {
    let sink = Arc::new(crate::event_sinks::CollectorScanPreviewSink::new());
    let started = engine
        .start_scan_preview(
            Arc::clone(&sink) as Arc<dyn crate::event_sinks::ScanPreviewEventSink>,
            uuid::Uuid::new_v4().to_string(),
            vec![crate::testing::app_path_of(source)],
            volume_id.clone(),
            50,
            crate::types::ScanPreviewPurpose::Transfer,
            cmdr_fs::os_junk_files::OsJunkFiles::Skip,
        )
        .await
        .expect("the scan starts");
    cmdr_fs::testing::wait_until_async(Duration::from_secs(30), "the scan's end", || {
        !sink.complete.lock().expect("the completions").is_empty()
    })
    .await;
    started.preview_id
}

/// Every drive but the boot one is scanned through its volume, which counts files and lists none.
/// The look still asks each item, in a folder too, and nothing the transfer leaves out.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_look_reaches_every_item_on_the_boot_drive_and_on_another() {
    let dir = TestDir::new("stream_losses_second_drive");
    let work = dir.join("work");
    fs::create_dir_all(work.join("sub")).expect("a tree");
    for name in ["a.txt", "sub/deep.txt", "sub/.DS_Store"] {
        fs::write(work.join(name), name).expect("a file");
    }
    let engine = TestOperations::new();
    engine.register_local_root();
    let other = cmdr_local::LocalVolume::local_folder("Data", dir.to_path_buf(), engine.host().volume_host().clone());
    engine
        .volumes()
        .register(&test_volume_id("data-drive"), Arc::new(other));

    for volume_id in ["root", "data-drive"] {
        for (wanted, found) in [
            ("a.txt", Some("a.txt")),
            ("deep.txt", Some("deep.txt")),
            ("sub", Some("sub")),
            ("work", Some("work")),
            ("nowhere", None),
            (".DS_Store", None),
        ] {
            let preview = finished_scan(&engine, &test_volume_id(volume_id), &work).await;
            let holds = |path: &Path| path.file_name().is_some_and(|name| name == wanted);
            assert_eq!(
                engine.first_in_preview(&preview, Dropped::All, holds).as_deref(),
                found,
                "{wanted} on {volume_id}"
            );
        }
    }
}

/// The real streams, through the real engines.
#[cfg(target_os = "windows")] // NTFS' alternate data streams; no other OS has them.
mod on_ntfs {
    use std::path::{Path, PathBuf};

    use super::*;
    use crate::event_sinks::{CollectorScanPreviewSink, ScanPreviewEventSink};
    use crate::scan_cache::ScanPreviewState;
    use crate::scan_preview::run_scan_preview;
    use crate::scan_watchdog::{SCAN_INACTIVITY_LIMIT, ScanTarget, ScanWatchdog};
    use crate::types::{LostMetadata, LostMetadataClass, MetadataLeftBehind, ScanPreviewPurpose, WriteOperationConfig};

    fn write_stream(item: &Path, name: &str) {
        let mut stream = item.as_os_str().to_owned();
        stream.push(":");
        stream.push(name);
        fs::write(stream, "another app's data").expect("a named stream");
    }

    /// A transfer dialog's scan preview of `sources`, walked to its end.
    fn finished_preview(engine: &TestOperations, sources: Vec<PathBuf>) -> String {
        let id = uuid::Uuid::new_v4().to_string();
        let state = Arc::new(ScanPreviewState {
            cancelled: std::sync::atomic::AtomicBool::new(false),
            progress_interval: Duration::from_millis(200),
            leaves_out: cmdr_fs::volume::LeftOutFiles::default(),
        });
        let events = Arc::new(CollectorScanPreviewSink::new());
        let watchdog = ScanWatchdog::start(
            engine,
            id.clone(),
            ScanTarget::of(&sources, cmdr_fs::volume::root_volume_id_ref()),
            SCAN_INACTIVITY_LIMIT,
            Arc::clone(&state),
            Arc::clone(&events) as Arc<dyn ScanPreviewEventSink>,
        );
        run_scan_preview(
            engine,
            events,
            id.clone(),
            sources,
            state,
            ScanPreviewPurpose::Transfer,
            watchdog,
        );
        id
    }

    fn holds(item: &Path) -> bool {
        holds_extra_stream_at(item)
    }

    const TAGS: &str = "com.apple.metadata:_kMDItemUserTags";

    fn tag(item: &Path) {
        cmdr_fs::metadata::set_xattr_at(item, TAGS.as_ref(), b"red").expect("a tag");
    }

    fn has_all_of(copy: &Path, original: &Path) -> bool {
        wears_every_stream_of(copy, original)
    }

    /// `src/work/` with a stream of its own, holding `tagged.txt` (a named stream), `web.txt`
    /// (the download mark alone), and `plain.txt`; and an empty `dst`.
    fn fixture() -> (TestDir, PathBuf, PathBuf) {
        let dir = TestDir::new("stream_losses");
        let work = dir.join("src").join("work");
        fs::create_dir_all(&work).expect("work");
        for name in ["tagged.txt", "web.txt", "plain.txt"] {
            fs::write(work.join(name), name).expect("a file");
        }
        write_stream(&work, "folder-tags");
        write_stream(&work.join("tagged.txt"), "extra");
        write_stream(&work.join("web.txt"), "Zone.Identifier");
        let dst = dir.join("dst");
        fs::create_dir(&dst).expect("dst");
        (dir, work, dst)
    }

    fn state(engine: &TestOperations, onto_fat: bool) -> Arc<WriteOperationState> {
        let state = engine.new_operation_state(Duration::ZERO);
        if onto_fat {
            state.destination_streams.drop_all_for_test();
        }
        Arc::new(state)
    }

    fn left_behind(sink: &CollectorEventSink) -> Option<MetadataLeftBehind> {
        let completions = sink.complete.lock().expect("the completions");
        assert_eq!(completions.len(), 1, "one completion");
        completions[0].metadata_left_behind.clone()
    }

    /// The file and the folder, ❌ not the download mark's file.
    fn two_items_lost_streams() -> Option<MetadataLeftBehind> {
        Some(MetadataLeftBehind {
            classes: vec![LostMetadata {
                class: LostMetadataClass::AlternateStreams,
                item_count: 2,
            }],
        })
    }

    fn copied(work: &Path, dst: &Path, onto_fat: bool) -> Option<MetadataLeftBehind> {
        let engine = TestOperations::new();
        let sink = CollectorEventSink::new();
        copy_files_with_progress_inner(
            &sink,
            &OperationId::from_wire("op-streams"),
            &state(&engine, onto_fat),
            &[work.to_path_buf()],
            dst,
            &WriteOperationConfig::default(),
        )
        .expect("the copy");
        left_behind(&sink)
    }

    #[test]
    fn a_copy_onto_a_drive_without_streams_says_what_stayed_behind() {
        let (_dir, work, dst) = fixture();
        assert_eq!(copied(&work, &dst, true), two_items_lost_streams());
    }

    #[test]
    fn a_copy_onto_ntfs_keeps_every_stream_and_says_nothing() {
        let (_dir, work, dst) = fixture();
        tag(&work);
        assert_eq!(copied(&work, &dst, false), None);
        assert!(holds(&dst.join("work").join("tagged.txt")));
        assert!(has_all_of(&dst.join("work"), &work));
    }

    /// `CopyFileExW` stands down for some places, and the plain loop carries the streams then.
    #[test]
    fn the_plain_loop_carries_a_files_streams_too() {
        let (_dir, work, dst) = fixture();
        let engine = TestOperations::new();
        let (from, to) = (work.join("tagged.txt"), dst.join("copied.txt"));
        tag(&from);
        write_stream(&from, "Zone.Identifier");
        crate::transfer::chunked_copy::chunked_copy_with_metadata(&from, &to, &state(&engine, false), None)
            .expect("the copy");
        assert!(has_all_of(&to, &from));
        assert!(fs::read(format!("{}:Zone.Identifier", to.display())).is_ok());
        let modified = |path: &Path| fs::metadata(path).and_then(|meta| meta.modified()).expect("a date");
        assert_eq!(modified(&to), modified(&from));
    }

    /// A link (a junction, which needs no privilege) keeps what's on itself, ❌ not its target's.
    #[test]
    fn a_copied_link_keeps_its_own_streams() {
        let (_dir, work, dst) = fixture();
        let (link, copy) = (dst.join("link"), dst.join("copy"));
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .args([&link, &work])
            .output()
            .is_ok_and(|output| output.status.success());
        assert!(made, "mklink /J");
        tag(&link);
        assert!(crate::local_disk::platform::copy_link(&link, &copy).is_ok());
        assert_eq!(cmdr_fs::metadata::xattr_names_at(&copy).expect("a list"), [TAGS]);
        assert!(
            !cmdr_fs::metadata::xattr_names_at(&work)
                .expect("a list")
                .contains(&TAGS.into())
        );
    }

    /// Between two NTFS drives the original folder goes, and nothing of it may go with it.
    #[test]
    fn a_move_between_ntfs_drives_takes_a_folders_streams_along() {
        let (_dir, work, dst) = fixture();
        tag(&work);
        let engine = TestOperations::new();
        let done = move_to(&state(&engine, false), std::slice::from_ref(&work), &dst, false);
        assert!(!work.exists() && done.metadata_left_behind.is_none());
        let landed = dst.join("work");
        assert_eq!(cmdr_fs::metadata::xattr_names_at(&landed).expect("a list"), [TAGS]);
        assert!(fs::read(format!("{}:folder-tags", landed.display())).is_ok());
    }

    /// A move deletes the originals, so the count is taken before it does.
    #[test]
    fn a_warned_move_between_drives_says_it_too() {
        let (_dir, work, dst) = fixture();
        let engine = TestOperations::new();
        let done = move_to(&state(&engine, true), std::slice::from_ref(&work), &dst, true);
        assert_eq!(done.metadata_left_behind, two_items_lost_streams());
        assert_eq!(done.appeared_during_move.map(|left| left.streams_kept_count), None);
        assert!(!work.exists(), "the originals went");
    }

    /// Nobody was told, so the file and the folder with streams stay, and nothing counts as lost.
    #[test]
    fn an_unwarned_move_between_drives_keeps_the_originals_that_hold_streams() {
        let (_dir, work, dst) = fixture();
        let engine = TestOperations::new();
        let done = move_to(&state(&engine, true), std::slice::from_ref(&work), &dst, false);
        assert!(holds(&work) && holds(&work.join("tagged.txt")));
        for gone in ["web.txt", "plain.txt"] {
            assert!(!work.join(gone).exists(), "must go: {gone}");
        }
        for arrived in ["tagged.txt", "web.txt", "plain.txt"] {
            assert!(dst.join("work").join(arrived).exists(), "must arrive: {arrived}");
        }
        // The folder stays for its file too, so it isn't counted beside it.
        assert_eq!(done.appeared_during_move.map(|left| left.streams_kept_count), Some(1));
        assert_eq!(done.metadata_left_behind, None);
    }

    /// NTFS keeps a file's streams, so there's nothing to warn about and the original goes.
    #[test]
    fn an_unwarned_move_onto_ntfs_takes_a_file_with_streams() {
        let (_dir, work, dst) = fixture();
        let engine = TestOperations::new();
        let tagged = work.join("tagged.txt");
        let done = move_to(&state(&engine, false), std::slice::from_ref(&tagged), &dst, false);
        assert!(!tagged.exists() && holds(&dst.join("tagged.txt")));
        assert!(done.appeared_during_move.is_none());
    }

    /// Before a transfer to a server: a tag alone goes along, another program's data doesn't.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_dialog_names_an_item_whose_streams_a_server_doesnt_get() {
        let (_dir, work, _dst) = fixture();
        tag(&work.join("plain.txt"));
        let engine = TestOperations::new();
        engine.register_local_root();
        let server: Arc<dyn Volume> = Arc::new(cmdr_fs::volume::InMemoryVolume::new("Server"));
        engine.volumes().register(&test_volume_id("server"), server);
        for (sources, found) in [
            (vec![work.join("web.txt"), work.join("plain.txt")], None),
            (vec![work.clone()], Some("tagged.txt")),
        ] {
            let preview = finished_preview(&engine, sources);
            let dir = crate::testing::app_path_buf("/docs");
            let said = engine.find_stream_left_behind(&preview, &test_volume_id("server"), &dir);
            assert_eq!(said.as_deref(), found);
        }
    }

    /// The dialog's look through a finished preview names one item, skips the download mark, and
    /// says nothing for a drive that keeps streams.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_finished_preview_names_an_item_that_holds_a_stream() {
        let (_dir, work, dst) = fixture();
        let engine = TestOperations::new();
        engine.register_local_root();
        for (sources, found) in [
            (vec![work.join("web.txt"), work.join("plain.txt")], None),
            (
                vec![work.join("plain.txt"), work.join("tagged.txt")],
                Some("tagged.txt"),
            ),
            (vec![work.clone()], Some("tagged.txt")),
        ] {
            let preview = finished_preview(&engine, sources);
            assert_eq!(engine.stream_in_preview(&preview, Dropped::All).as_deref(), found);
            assert_eq!(
                engine.find_stream_left_behind(
                    &preview,
                    cmdr_fs::volume::root_volume_id_ref(),
                    &crate::testing::app_path_of(&dst)
                ),
                None,
                "NTFS keeps them"
            );
        }
    }
}
