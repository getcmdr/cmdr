//! A server stops answering in the middle of a transfer while its session still
//! reads connected, and the transfer waits for it (#2119). Through the real copy
//! and move pipelines, on a paused clock: a ten-minute silence takes no time.
//!
//! The session that's really gone is `copy_outage_tests.rs`; a real SMB client
//! against a real silent Samba is `tests/backend_suites/smb_silent_server_test.rs`.

use super::*;
use crate::event_sinks::CollectorEventSink;
use crate::outage_slot::OutagePolicy;
use crate::testing::TestOperations;
use crate::transfer::retry::MAX_FRUITLESS_RUNS;
use crate::transfer::silent_server_test_support::{Falls, SilentServer};
use crate::types::{TransferWaitReason, WriteOperationError};
use cmdr_fs::app_path;
use cmdr_fs::volume::host::VolumeHost;
use cmdr_fs::volume::{BackendKind, InMemoryVolume, Volume, VolumeError};
use tokio::time::Instant;

const SECOND: Duration = Duration::from_secs(1);
const MINUTE: Duration = Duration::from_secs(60);
const FOREVER: Duration = Duration::from_secs(24 * 60 * 60);
/// Eight of the in-memory volume's 64 KiB chunks.
const FILE_BYTES: usize = 512 * 1024;
const CHUNK: u64 = 64 * 1024;

const SERVERS: [BackendKind; 4] = [
    BackendKind::Smb,
    BackendKind::Sftp,
    BackendKind::S3,
    BackendKind::Webdav,
];

fn bytes_of(seed: usize) -> Vec<u8> {
    (0..FILE_BYTES).map(|i| ((i + seed) % 251) as u8).collect()
}

/// Lets `time` go by on the cell's paused clock.
async fn pass(time: Duration) {
    // allowed-test-sleep: virtual time on a `start_paused` runtime, so nothing really waits.
    tokio::time::sleep(time).await;
}

/// A volume holding `/f0.bin`, `/f1.bin`, and so on.
async fn holding(files: usize) -> Arc<InMemoryVolume> {
    let volume = Arc::new(InMemoryVolume::new("Local").with_space_info(1_000_000_000, 1_000_000_000));
    fill(&volume, files).await;
    volume
}

async fn fill(volume: &InMemoryVolume, files: usize) {
    for n in 0..files {
        let path = crate::testing::app_path_buf(&format!("/f{n}.bin"));
        volume.create_file(&path, &bytes_of(n)).await.expect("a test file");
    }
}

fn nas(kind: BackendKind) -> Arc<SilentServer> {
    SilentServer::new(kind, "silent-nas", InMemoryVolume::new("Testnas"))
}

async fn content(volume: &InMemoryVolume, path: &str) -> Option<Vec<u8>> {
    let path = crate::testing::app_path_buf(path);
    let mut stream = volume.open_read_stream(&path).await.ok()?;
    let mut bytes = Vec::new();
    while let Some(chunk) = stream.next_chunk().await {
        bytes.extend_from_slice(&chunk.expect("a chunk"));
    }
    Some(bytes)
}

/// Every file landed whole, and nothing of ours is left beside them.
async fn assert_landed(volume: &InMemoryVolume, files: usize) {
    for n in 0..files {
        let landed = content(volume, &format!("/f{n}.bin")).await;
        assert!(landed == Some(bytes_of(n)), "f{n}.bin must land whole");
    }
    let names = volume.list_directory(app_path!("/"), None).await.expect("the root");
    assert_eq!(names.len(), files, "nothing of ours is left: {names:?}");
}

struct Transfer {
    engine: TestOperations,
    state: Arc<WriteOperationState>,
    sink: Arc<CollectorEventSink>,
    id: std::sync::Mutex<Option<OperationId>>,
}

impl Transfer {
    fn new() -> Self {
        // On the cell's own paused runtime, so every task the engine spawns runs
        // on its clock.
        let host = VolumeHost::builder().runtime(tokio::runtime::Handle::current()).build();
        let engine = TestOperations::with(|builder| builder.volume_host(host));
        let state = Arc::new(engine.new_operation_state(Duration::from_millis(50)));
        Self {
            engine,
            state,
            sink: Arc::new(CollectorEventSink::new()),
            id: std::sync::Mutex::new(None),
        }
    }

    async fn copy(&self, source: Arc<dyn Volume>, dest: Arc<dyn Volume>, files: usize) -> Result<(), WriteFailure> {
        self.run(source, dest, files, false).await
    }

    async fn run(
        &self,
        source: Arc<dyn Volume>,
        dest: Arc<dyn Volume>,
        files: usize,
        moves: bool,
    ) -> Result<(), WriteFailure> {
        let op = self.engine.register_state("silent-server", Arc::clone(&self.state));
        let id = op.id().to_owned();
        *self.id.lock_ignore_poison() = Some(id.clone());
        let sink = Arc::clone(&self.sink) as Arc<dyn OperationEventSink>;
        let sources: Vec<_> = (0..files)
            .map(|n| crate::testing::app_path_buf(&format!("/f{n}.bin")))
            .collect();
        let config = VolumeCopyConfig {
            progress_interval_ms: 0,
            ..VolumeCopyConfig::default()
        };
        if moves {
            crate::transfer::volume::move_volumes_with_progress(
                sink,
                &id,
                &self.state,
                source,
                &sources,
                dest,
                app_path!("/"),
                &config,
            )
            .await
        } else {
            copy_volumes_with_progress(sink, &id, &self.state, source, &sources, dest, app_path!("/"), &config).await
        }
    }

    fn cancel(&self) {
        let id = self.id.lock_ignore_poison().clone().expect("a running transfer");
        self.engine.cancel_write_operation(&id, false);
    }

    /// Resolves once the transfer waits for a server.
    async fn waits(&self) {
        while self.state.outage.waiting_for().is_none() {
            pass(Duration::from_millis(10)).await;
        }
    }
}

/// The drops people see, on an upload: a second, a minute, ten minutes. Each is
/// waited out, whichever server it is, and the bytes land once and whole.
#[tokio::test(start_paused = true)]
async fn an_upload_waits_out_a_silence_of_a_second_a_minute_and_ten_minutes() {
    for kind in SERVERS {
        for silence in [SECOND, MINUTE, 10 * MINUTE] {
            for falls in [Falls::BeforeTheCall, Falls::AfterTheCall] {
                let nas = nas(kind);
                nas.fall_silent_at_write(1, silence, falls);
                let t = Transfer::new();
                let began = Instant::now();

                t.copy(holding(3).await, nas.clone(), 3)
                    .await
                    .unwrap_or_else(|e| panic!("{kind:?} silent for {silence:?}, {falls:?}: {:?}", e.error));

                assert_landed(&nas.inner, 3).await;
                let late = began.elapsed().saturating_sub(silence);
                assert!(
                    late <= 2 * MINUTE,
                    "{kind:?} {silence:?}: noticed {late:?} after it was back"
                );
            }
        }
    }
}

/// The same on the way down, cut in the middle of a file and at an open.
#[tokio::test(start_paused = true)]
async fn a_download_waits_out_a_silence_in_the_middle_of_a_file() {
    for kind in SERVERS {
        for silence in [SECOND, MINUTE, 10 * MINUTE] {
            let nas = nas(kind);
            fill(&nas.inner, 3).await;
            nas.fall_silent_mid_read(3 * CHUNK, silence);
            let local = holding(0).await;
            let t = Transfer::new();

            t.copy(nas, local.clone(), 3)
                .await
                .unwrap_or_else(|e| panic!("{kind:?} silent for {silence:?}: {:?}", e.error));

            assert_landed(&local, 3).await;
        }
    }
}

/// A server that stops sending under a pause outlasted the pause: the download asks nothing more of
/// it until the resume, and then fetches the rest without spending any of the file's patience, of
/// which there's none here.
#[tokio::test(start_paused = true)]
async fn a_download_the_server_cut_during_a_pause_costs_no_patience() {
    for kind in SERVERS {
        let nas = nas(kind);
        fill(&nas.inner, 1).await;
        nas.fall_silent_mid_read(3 * CHUNK, MINUTE);
        let local = holding(0).await;
        let mut t = Transfer::new();
        t.state = Arc::new(
            t.engine
                .new_operation_state(Duration::from_millis(50))
                .with_outage_policy(OutagePolicy {
                    budget: Duration::ZERO,
                    ..OutagePolicy::default()
                }),
        );
        let (ended, ()) = tokio::join!(t.copy(nas.clone(), local.clone(), 1), async {
            pass(SECOND).await;
            t.state.pause_gate.pause();
            pass(5 * MINUTE).await;
            let asked = nas.calls();
            pass(22 * MINUTE).await;
            assert_eq!(nas.calls(), asked, "{kind:?}: a paused download asks nothing");
            t.state.pause_gate.resume();
        });

        ended.unwrap_or_else(|e| panic!("{kind:?}: {:?}", e.error));
        assert_landed(&local, 1).await;
    }
}

/// A server that never answers again is lost after the budget: the whole job
/// stops on it, with the server's name and the wait as the reason.
#[tokio::test(start_paused = true)]
async fn a_server_silent_for_good_is_lost_after_fifteen_minutes() {
    let nas = nas(BackendKind::Smb);
    nas.fall_silent_at_write(1, FOREVER, Falls::BeforeTheCall);
    let t = Transfer::new();
    let began = Instant::now();

    let failed = t.copy(holding(3).await, nas.clone(), 3).await.expect_err("it's gone");

    let WriteOperationError::ServerConnectionLost {
        volume_name,
        gave_up_after_secs,
        ..
    } = &failed.error
    else {
        panic!("a spent budget is a lost server, got {:?}", failed.error);
    };
    assert_eq!(volume_name, "Testnas");
    assert!(
        gave_up_after_secs.is_some_and(|secs| (900..1000).contains(&secs)),
        "{gave_up_after_secs:?}"
    );
    assert!(began.elapsed() < 18 * MINUTE, "it ended after {:?}", began.elapsed());
    for n in 0..3 {
        let there = content(&nas.inner, &format!("/f{n}.bin")).await;
        assert!(
            there.is_none_or(|bytes| bytes == bytes_of(n)),
            "f{n}.bin is whole or not there"
        );
    }
}

/// The budget is the file's own: one that breaks the connection by itself is
/// stopped after a set number of runs, however much its neighbors get done.
#[tokio::test(start_paused = true)]
async fn a_file_that_breaks_the_session_itself_ends_after_its_fruitless_runs() {
    let nas = nas(BackendKind::Smb);
    nas.break_every_write_after("f1", 2 * CHUNK);
    let t = Transfer::new();
    let began = Instant::now();

    let failed = t
        .copy(holding(5).await, nas.clone(), 5)
        .await
        .expect_err("it can't land");

    assert!(
        matches!(failed.error, WriteOperationError::ServerConnectionLost { .. }),
        "got {:?}",
        failed.error
    );
    assert!(
        nas.writes() <= 4 + 1 + MAX_FRUITLESS_RUNS as usize,
        "the four others once each, and this one's capped runs: {}",
        nas.writes()
    );
    assert!(began.elapsed() < 10 * MINUTE, "took {:?}", began.elapsed());
    assert_eq!(content(&nas.inner, "/f1.bin").await, None);
}

/// A file that gets a bit further each time keeps its place for as long as that
/// takes: eight silences of ten minutes are more than an hour, and every one
/// found new bytes at the destination. Carried on, and sent over from its start.
#[tokio::test(start_paused = true)]
async fn a_file_that_gains_bytes_each_time_outlasts_any_number_of_silences() {
    let volumes = [
        InMemoryVolume::new("Testnas").with_continuable_writes(),
        InMemoryVolume::new("Testnas"),
    ];
    for inner in volumes {
        let nas = SilentServer::new(BackendKind::Smb, "creeping", inner);
        nas.creep_forward(CHUNK, 10 * MINUTE);
        let t = Transfer::new();
        let began = Instant::now();

        t.copy(holding(1).await, nas.clone(), 1)
            .await
            .unwrap_or_else(|e| panic!("{:?}", e.error));

        assert_landed(&nas.inner, 1).await;
        assert!(
            began.elapsed() > 60 * MINUTE,
            "took {:?} in {} writes",
            began.elapsed(),
            nas.writes()
        );
    }
}

/// The server published a file whole at its name and only its answer got lost (an S3 PUT). The
/// silence outlasts the first look too, so the proof itself is cut off: asked
/// again, ❌ never read as "somebody else's file" and failed on.
#[tokio::test(start_paused = true)]
async fn a_published_file_whose_answer_was_lost_counts_once_and_never_clashes_with_itself() {
    for silence in [SECOND, MINUTE, 10 * MINUTE] {
        let nas = nas(BackendKind::Smb);
        nas.publish_writes_whole();
        nas.fall_silent_at_write(1, silence, Falls::AfterTheCall);
        let t = Transfer::new();

        t.copy(holding(3).await, nas.clone(), 3)
            .await
            .unwrap_or_else(|e| panic!("silent for {silence:?}: {:?}", e.error));

        assert_landed(&nas.inner, 3).await;
        assert_eq!(nas.writes(), 3, "no file was sent twice");
    }
}

/// The server gets to such a write only as Cmdr sends it again, so the look in between
/// found nothing, and the second write meets the first one's file. It's ours, byte for byte. ❌
/// Never "already exists", which ended the whole copy on it.
#[tokio::test(start_paused = true)]
async fn a_published_file_the_server_gets_to_late_never_clashes_with_itself() {
    for silence in [MINUTE, 10 * MINUTE] {
        let nas = nas(BackendKind::Smb);
        nas.publish_writes_whole();
        nas.finish_a_write_late(1, silence);
        let t = Transfer::new();

        t.copy(holding(3).await, nas.clone(), 3)
            .await
            .unwrap_or_else(|e| panic!("silent for {silence:?}: {:?}", e.error));

        assert_landed(&nas.inner, 3).await;
    }
}

/// The file landed whole, and the session Cmdr gave up on still has it open as Cmdr looks: "in use"
/// is no answer yet, ❌ never "not ours".
#[tokio::test(start_paused = true)]
async fn a_published_file_its_old_session_still_holds_is_asked_about_again() {
    let nas = nas(BackendKind::Smb);
    nas.publish_writes_whole();
    nas.fall_silent_at_write(1, MINUTE, Falls::AfterTheCall);
    nas.hold_open_for(4);
    let t = Transfer::new();

    t.copy(holding(3).await, nas.clone(), 3)
        .await
        .unwrap_or_else(|e| panic!("{:?}", e.error));

    assert_landed(&nas.inner, 3).await;
    assert_eq!(nas.writes(), 3, "no file was sent twice");
}

/// Held for good, it can't be proven ours, so it stays and the copy ends on it, within a minute of
/// the server being back.
#[tokio::test(start_paused = true)]
async fn a_published_file_held_for_good_ends_as_the_clash_it_may_be() {
    let nas = nas(BackendKind::Smb);
    nas.publish_writes_whole();
    nas.fall_silent_at_write(1, MINUTE, Falls::AfterTheCall);
    nas.hold_open_for(usize::MAX);
    let t = Transfer::new();
    let began = Instant::now();

    let failed = t
        .copy(holding(3).await, nas.clone(), 3)
        .await
        .expect_err("nobody can say");

    assert!(
        matches!(failed.error, WriteOperationError::DestinationExists { .. }),
        "{:?}",
        failed.error
    );
    assert!(began.elapsed() < 3 * MINUTE, "took {:?}", began.elapsed());
    assert!(
        content(&nas.inner, "/f1.bin").await == Some(bytes_of(1)),
        "it stays whole"
    );
}

/// Somebody else's file turns up there instead, as long as ours: it stays, and the copy says so,
/// after one more look and no more.
#[tokio::test(start_paused = true)]
async fn a_file_somebody_saved_where_a_published_one_was_late_stays() {
    let nas = nas(BackendKind::Smb);
    nas.publish_writes_whole();
    nas.finish_a_write_late(1, MINUTE);
    let t = Transfer::new();
    let theirs = vec![7; FILE_BYTES];
    let saves = async {
        t.waits().await;
        nas.save_before_the_late_write(&theirs);
    };

    let (copied, ()) = tokio::join!(t.copy(holding(3).await, nas.clone(), 3), saves);

    let error = copied.expect_err("it's somebody else's").error;
    assert!(
        matches!(error, WriteOperationError::DestinationExists { .. }),
        "{error:?}"
    );
    assert!(content(&nas.inner, "/f1.bin").await == Some(theirs), "theirs survives");
}

/// The silence falls between the temporary file and its final name, with the
/// rename done or not. The whole temp lands as it is, once.
#[tokio::test(start_paused = true)]
async fn a_silence_at_the_final_rename_lands_the_file_once_without_sending_it_again() {
    for falls in [Falls::BeforeTheCall, Falls::AfterTheCall] {
        for silence in [SECOND, MINUTE, 10 * MINUTE] {
            let nas = nas(BackendKind::Smb);
            nas.fall_silent_at_rename(1, silence, falls);
            let t = Transfer::new();

            t.copy(holding(3).await, nas.clone(), 3)
                .await
                .unwrap_or_else(|e| panic!("{falls:?}, silent for {silence:?}: {:?}", e.error));

            assert_landed(&nas.inner, 3).await;
            assert_eq!(nas.writes(), 3, "{falls:?} {silence:?}: no file was sent twice");
        }
    }
}

/// A move removes an original only once its copy has its final name, and none
/// when the server is lost before that.
#[tokio::test(start_paused = true)]
async fn a_move_keeps_every_original_until_its_copy_has_landed() {
    for falls in [Falls::BeforeTheCall, Falls::AfterTheCall] {
        for silence in [MINUTE, FOREVER] {
            let nas = nas(BackendKind::Smb);
            nas.fall_silent_at_rename(1, silence, falls);
            let local = holding(3).await;
            let t = Transfer::new();

            let moved = t.run(local.clone(), nas.clone(), 3, true).await;

            assert_eq!(moved.is_ok(), silence == MINUTE, "{falls:?} {silence:?}: {moved:?}");
            for n in 0..3 {
                let path = format!("/f{n}.bin");
                let kept = content(&local, &path).await == Some(bytes_of(n));
                let landed = content(&nas.inner, &path).await == Some(bytes_of(n));
                assert!(kept || landed, "{falls:?} {silence:?}: f{n}.bin is nowhere");
                assert!(moved.is_err() || !kept, "f{n}.bin was moved, so its original goes");
            }
        }
    }
}

/// What no waiting can fix is said at once: no wait, no second try.
#[tokio::test(start_paused = true)]
async fn a_refusal_fails_at_once() {
    let refusals = [
        VolumeError::PermissionDenied {
            path: "/f0.bin".into(),
            raw_os_error: None,
        },
        VolumeError::StorageFull { message: "full".into() },
        VolumeError::ReadOnly("/f0.bin".into()),
    ];
    for refusal in refusals {
        let nas = nas(BackendKind::Smb);
        nas.refuse_writes_with(refusal.clone());
        let t = Transfer::new();
        let began = Instant::now();

        t.copy(holding(1).await, nas.clone(), 1)
            .await
            .expect_err("a refusal stands");

        assert_eq!(nas.writes(), 1, "{refusal:?}");
        assert!(began.elapsed() < SECOND, "{refusal:?} took {:?}", began.elapsed());
    }
}

/// Cancel ends the wait at once: between two tries, and inside a try the server
/// isn't answering.
#[tokio::test(start_paused = true)]
async fn a_cancel_ends_the_wait_at_once_between_tries_and_inside_one() {
    // The first try times out at 30 s, and the next goes out 250 ms later.
    for into_the_wait in [Duration::from_millis(100), 10 * SECOND] {
        let nas = nas(BackendKind::Smb);
        nas.fall_silent_at_write(0, FOREVER, Falls::BeforeTheCall);
        let t = Transfer::new();
        let cancel = async {
            t.waits().await;
            pass(into_the_wait).await;
            t.cancel();
            Instant::now()
        };

        let (copied, cancelled_at) = tokio::join!(t.copy(holding(1).await, nas.clone(), 1), cancel);

        let failed = copied.expect_err("cancelled");
        assert!(
            matches!(failed.error, WriteOperationError::Cancelled { .. }),
            "{:?}",
            failed.error
        );
        // The temp's inline cleanup may take its own five seconds, no more.
        let took = cancelled_at.elapsed();
        assert!(took <= 6 * SECOND, "{into_the_wait:?} in: the cancel took {took:?}");
        assert_eq!(content(&nas.inner, "/f0.bin").await, None);
    }
}

/// The same for a write that's carried on: it reports where it starts before the
/// server answers, which is no sign that the server moves again.
#[tokio::test(start_paused = true)]
async fn a_cancel_ends_a_carried_on_write_the_server_is_not_answering() {
    let inner = InMemoryVolume::new("Testnas").with_continuable_writes();
    let nas = SilentServer::new(BackendKind::Smb, "carried-on", inner);
    nas.creep_forward(CHUNK, FOREVER);
    let t = Transfer::new();
    let cancel = async {
        t.waits().await;
        pass(10 * SECOND).await;
        assert_eq!(nas.writes(), 2, "the carried-on write is out");
        assert_eq!(t.state.outage.waiting_for().as_deref(), Some("Testnas"));
        t.cancel();
        Instant::now()
    };

    let (copied, cancelled_at) = tokio::join!(t.copy(holding(1).await, nas.clone(), 1), cancel);

    copied.expect_err("cancelled");
    let took = cancelled_at.elapsed();
    assert!(took <= 6 * SECOND, "the cancel took {took:?}");
}

/// Pause holds the wait: an hour passes and the server isn't asked once. Resume
/// asks it at once, with the whole budget ahead.
#[tokio::test(start_paused = true)]
async fn a_pause_holds_the_wait_and_a_resume_goes_on_with_a_fresh_budget() {
    let nas = nas(BackendKind::Smb);
    // Outlasts the pause by ten minutes, and the budget by far.
    nas.fall_silent_at_write(0, 71 * MINUTE, Falls::BeforeTheCall);
    let t = Transfer::new();
    let pause = async {
        t.waits().await;
        t.state.pause_gate.pause();
        pass(MINUTE).await;
        let asked = nas.calls();
        pass(59 * MINUTE).await;
        assert_eq!(nas.calls(), asked, "a paused transfer asks nothing");
        t.state.pause_gate.resume();
        pass(2 * SECOND).await;
        assert!(nas.calls() > asked, "a resumed one asks at once");
    };

    let (copied, ()) = tokio::join!(t.copy(holding(1).await, nas.clone(), 1), pause);

    copied.unwrap_or_else(|e| panic!("{:?}", e.error));
    assert_landed(&nas.inner, 1).await;
}

/// The person sees the wait the way every server wait is shown, with no speed
/// and no time left beside it.
#[tokio::test(start_paused = true)]
async fn the_wait_names_the_server_and_shows_no_speed_or_time_left() {
    let nas = nas(BackendKind::Smb);
    nas.fall_silent_at_write(1, 5 * MINUTE, Falls::BeforeTheCall);
    let t = Transfer::new();

    t.copy(holding(2).await, nas, 2)
        .await
        .unwrap_or_else(|e| panic!("{:?}", e.error));

    let progress = t.sink.progress.lock_ignore_poison();
    let waiting: Vec<_> = progress
        .iter()
        .filter(|event| {
            event
                .activity
                .as_ref()
                .is_some_and(|activity| activity.waiting_on == TransferWaitReason::Reconnecting)
        })
        .collect();
    assert!(waiting.len() > 60, "it's said throughout, not once: {}", waiting.len());
    for event in waiting {
        let activity = event.activity.as_ref().expect("filtered on it");
        assert_eq!(activity.reconnecting_volume.as_deref(), Some("Testnas"));
        assert_eq!(
            (event.bytes_per_second, event.files_per_second, event.eta_seconds),
            (None, None, None)
        );
    }
    assert_eq!(t.state.outage.waiting_for(), None, "and it's over with the copy");
}

/// One file waiting while its neighbors move is no wait of the operation's.
#[tokio::test(start_paused = true)]
async fn a_transfer_whose_other_files_move_never_says_it_waits() {
    let t = Transfer::new();
    let moving = t.state.outage.file_in_flight();
    let nas = nas(BackendKind::Smb);
    nas.fall_silent_at_write(0, MINUTE, Falls::BeforeTheCall);

    t.copy(holding(1).await, nas, 1)
        .await
        .unwrap_or_else(|e| panic!("{:?}", e.error));

    drop(moving);
    let progress = t.sink.progress.lock_ignore_poison();
    assert!(progress.iter().all(|event| {
        event
            .activity
            .as_ref()
            .is_none_or(|activity| activity.waiting_on != TransferWaitReason::Reconnecting)
    }));
}

/// A second operation, on another server, finishes while the first one waits.
#[tokio::test(start_paused = true)]
async fn an_operation_on_another_server_is_not_held_up() {
    let silent = nas(BackendKind::Smb);
    silent.fall_silent_at_write(0, 10 * MINUTE, Falls::BeforeTheCall);
    let other = SilentServer::new(BackendKind::Sftp, "other-server", InMemoryVolume::new("Other"));
    let (first, second) = (Transfer::new(), Transfer::new());
    let began = Instant::now();
    let beside = async {
        first.waits().await;
        let started = Instant::now();
        let copied = second.copy(holding(3).await, other.clone(), 3).await;
        (copied, started.elapsed())
    };

    let (waited, (copied, took)) = tokio::join!(first.copy(holding(1).await, silent.clone(), 1), beside);

    copied.unwrap_or_else(|e| panic!("{:?}", e.error));
    assert!(took < SECOND, "the other server's copy took {took:?}");
    waited.unwrap_or_else(|e| panic!("{:?}", e.error));
    assert!(began.elapsed() >= 9 * MINUTE);
    assert_landed(&silent.inner, 1).await;
    assert_landed(&other.inner, 3).await;
}

/// An unplugged phone keeps its two quick tries: nothing plugs it back in while
/// a copy waits. Beside a NAS that's fine, the NAS isn't blamed for it either.
#[tokio::test(start_paused = true)]
async fn a_phone_keeps_its_quick_tries() {
    let phone = nas(BackendKind::Mtp);
    phone.break_every_write_after("f0", CHUNK);
    let t = Transfer::new();
    let began = Instant::now();

    let failed = t.copy(holding(1).await, phone.clone(), 1).await.expect_err("it's gone");

    assert!(
        matches!(failed.error, WriteOperationError::DeviceDisconnected { .. }),
        "{:?}",
        failed.error
    );
    assert_eq!(phone.writes(), 3);
    assert!(began.elapsed() < 5 * SECOND, "took {:?}", began.elapsed());

    let phone = nas(BackendKind::Mtp);
    fill(&phone.inner, 1).await;
    phone.fall_silent_mid_read(CHUNK, FOREVER);
    let t = Transfer::new();
    let began = Instant::now();
    let failed = t.copy(phone, nas(BackendKind::Smb), 1).await.expect_err("it's gone");
    assert!(
        !matches!(failed.error, WriteOperationError::ServerConnectionLost { .. }),
        "the NAS answered all along: {:?}",
        failed.error
    );
    assert!(began.elapsed() < 5 * MINUTE, "took {:?}", began.elapsed());
}
