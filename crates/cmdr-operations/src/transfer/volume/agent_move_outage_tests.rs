//! An agent's move whose DESTINATION share drops while the walk asks whether an entry may land
//! there (#2594). The check looks at the share, so it can't be made while the share is out: the
//! move waits for it like for any other step, and carries on only with an answer. ❗ No entry
//! lands on a check nobody could make, however the wait ends.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use cmdr_fs::app_path;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::wait_until_async;
use cmdr_fs::volume::{ConnectionState, InMemoryVolume, Volume};

use super::*;
use crate::event_sinks::CollectorEventSink;
use crate::host::{Grounds, ProtectedEntries};
use crate::outage_slot::OutagePolicy;
use crate::testing::{TestOperations, app_path_buf};
use crate::transfer::outage_volume_test_support::OutageVolume;
use crate::types::{StartAnswers, WriteOperationError, WriteOperationType};

const WAIT: Duration = Duration::from_secs(10);
const CADENCE: &[Duration] = &[Duration::from_millis(10), Duration::from_millis(20)];

/// Protects `private`, if anything. The share drops as the walk asks about `drops_at`, and every question while
/// it's out has no answer, as the app's own check of a mount that's gone.
struct NeedsTheShare {
    share: Arc<OutageVolume>,
    drops_at: &'static str,
    dropped: AtomicBool,
    asked_while_out: AtomicUsize,
    /// What a question gets while the share is out.
    while_out: Grounds,
    private: Option<&'static str>,
    /// The move waits for the share no time at all.
    gives_up_at_once: bool,
}

impl ProtectedEntries for NeedsTheShare {
    fn sits_in(&self, path: &AppPath, _is_directory: bool) -> Grounds {
        Grounds {
            private: self.private.is_some_and(|private| path.wire() == private),
            ..Grounds::NONE
        }
    }
    fn lands_in(&self, path: &AppPath, _is_directory: bool) -> Grounds {
        if path.wire() == self.drops_at && !self.dropped.swap(true, Ordering::SeqCst) {
            self.share.go_away();
        }
        if self.share.connection_state().is_some_and(ConnectionState::is_live) {
            return Grounds::NONE;
        }
        self.asked_while_out.fetch_add(1, Ordering::SeqCst);
        self.while_out
    }
}

/// `/trip` with nine files: two in `a`, three in `b`, four in `c`.
const FILES: usize = 9;

struct Rig {
    engine: TestOperations,
    source: Arc<InMemoryVolume>,
    dest: Arc<InMemoryVolume>,
    share: Arc<OutageVolume>,
    check: Arc<NeedsTheShare>,
    state: Arc<WriteOperationState>,
    events: Arc<CollectorEventSink>,
    name: &'static str,
}

async fn rig(name: &'static str) -> Rig {
    rig_where(name, |_| {}).await
}

async fn rig_where(name: &'static str, set: impl FnOnce(&mut NeedsTheShare)) -> Rig {
    let source = Arc::new(InMemoryVolume::new("Local").with_space_info(10_000_000, 10_000_000));
    source.create_directory(app_path!("/trip")).await.unwrap();
    for (folder, files) in [("a", 2), ("b", 3), ("c", 4)] {
        source
            .create_directory(&app_path_buf(&format!("/trip/{folder}")))
            .await
            .unwrap();
        for n in 0..files {
            source
                .create_file(&app_path_buf(&format!("/trip/{folder}/f{n}.txt")), b"photo")
                .await
                .unwrap();
        }
    }
    let dest = Arc::new(InMemoryVolume::new("Testnas").with_space_info(10_000_000, 10_000_000));
    let share = OutageVolume::wrap(Arc::clone(&dest), name);
    let mut check = NeedsTheShare {
        share: Arc::clone(&share),
        drops_at: "/trip/b",
        dropped: AtomicBool::new(false),
        asked_while_out: AtomicUsize::new(0),
        while_out: Grounds::NO_ANSWER,
        private: None,
        gives_up_at_once: false,
    };
    set(&mut check);
    let check = Arc::new(check);
    let hook = Arc::clone(&check) as Arc<dyn ProtectedEntries>;
    let engine = TestOperations::with(|builder| builder.protected_entries(hook));
    let budget = match check.gives_up_at_once {
        true => Duration::ZERO,
        false => Duration::from_secs(30),
    };
    let state = Arc::new(
        engine
            .new_operation_state(Duration::from_millis(50))
            .with_outage_policy(OutagePolicy {
                budget,
                cadence: CADENCE,
                poll_every: Duration::from_millis(5),
                attempt_timeout: Duration::from_secs(1),
            })
            .answering(Some(StartAnswers::skipping_clashes()))
            .leaving_out_protected(),
    );
    Rig {
        engine,
        source,
        dest,
        share,
        check,
        state,
        events: Arc::new(CollectorEventSink::new()),
        name,
    }
}

impl Rig {
    async fn run(&self) -> Result<(), WriteFailure> {
        let op = self.engine.register_state(self.name, Arc::clone(&self.state));
        move_volumes_with_progress(
            Arc::clone(&self.events) as Arc<dyn OperationEventSink>,
            op.id(),
            &self.state,
            Arc::clone(&self.source) as Arc<dyn Volume>,
            &[app_path_buf("/trip")],
            Arc::clone(&self.share) as Arc<dyn Volume>,
            app_path!("/"),
            &VolumeCopyConfig::default(),
        )
        .await
    }

    /// Runs `then` once the move waits for the share.
    fn once_it_waits(&self, then: impl FnOnce() + Send + 'static) {
        let state = Arc::clone(&self.state);
        tokio::spawn(async move {
            wait_until_async(WAIT, "the move to wait for the share", || {
                state.outage.waiting_for().is_some()
            })
            .await;
            then();
        });
    }

    /// Everything `/trip/b` and `/trip/c` hold is at the source and nowhere else: the check nobody
    /// could make let nothing through, and the answer counts all of it.
    async fn assert_the_rest_stayed(&self) {
        // `a`'s two files may still be on their way as the share drops.
        assert!(
            Self::files_in(&self.dest).await <= 2,
            "only what was asked about before the drop"
        );
        assert_eq!(Self::files_in(&self.source).await + self.state.endings.moved(), FILES);
        assert!(
            !self.dest.exists(app_path!("/trip/b")).await,
            "nothing landed unchecked"
        );
        assert_eq!(self.state.skips.snapshot().total, 0, "no file is called private");
        let not_done = self.state.endings.not_done(WriteOperationType::Move);
        assert_eq!(
            not_done,
            Some(Self::files_in(&self.source).await as u64),
            "the answer counts every file still in its old place"
        );
    }

    async fn files_in(volume: &InMemoryVolume) -> usize {
        let mut files = 0;
        for (folder, most) in [("a", 2), ("b", 3), ("c", 4)] {
            for n in 0..most {
                let path = app_path_buf(&format!("/trip/{folder}/f{n}.txt"));
                files += usize::from(volume.exists(&path).await);
            }
        }
        files
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_whose_share_drops_at_the_landing_check_waits_and_moves_everything() {
    let rig = rig("agent-check-comes-back").await;
    let share = Arc::clone(&rig.share);
    rig.once_it_waits(move || share.become_reachable());

    rig.run().await.expect("the share came back within the budget");

    assert!(
        rig.check.asked_while_out.load(Ordering::SeqCst) >= 1,
        "the check met the outage"
    );
    assert_eq!(rig.state.skips.snapshot().total, 0, "nothing was private");
    assert_eq!(Rig::files_in(&rig.dest).await, FILES);
    assert_eq!(Rig::files_in(&rig.source).await, 0, "the originals went");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_share_that_never_comes_back_stops_the_move_and_nothing_lands_unchecked() {
    let rig = rig_where("agent-check-gives-up", |check| check.gives_up_at_once = true).await;

    let failure = rig.run().await.expect_err("the share stayed away");

    assert!(
        matches!(failure.error, WriteOperationError::ServerConnectionLost { .. }),
        "it says why: {:?}",
        failure.error
    );
    rig.assert_the_rest_stayed().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cancel_ends_the_wait_for_a_check() {
    let rig = rig("agent-check-cancelled").await;
    let state = Arc::clone(&rig.state);
    rig.once_it_waits(move || {
        let _ = state.request_stop(crate::operation_intent::StopRequest::KeepPartials);
    });

    let failure = rig.run().await.expect_err("it was canceled");

    assert!(
        matches!(failure.error, WriteOperationError::Cancelled { .. }),
        "{:?}",
        failure.error
    );
    rig.assert_the_rest_stayed().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_switched_off_connection_ends_the_wait_for_a_check() {
    let rig = rig("agent-check-switched-off").await;
    let share = Arc::clone(&rig.share);
    rig.once_it_waits(move || share.switch_off());

    let failure = rig.run().await.expect_err("nobody dials a switched-off share");

    assert!(
        matches!(failure.error, WriteOperationError::DirectConnectionOff { .. }),
        "{:?}",
        failure.error
    );
    rig.assert_the_rest_stayed().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_share_that_wants_a_new_sign_in_ends_the_wait_for_a_check() {
    let rig = rig("agent-check-sign-in").await;
    let share = Arc::clone(&rig.share);
    rig.once_it_waits(move || share.require_sign_in());

    let failure = rig.run().await.expect_err("only a person can sign in");

    assert!(
        matches!(failure.error, WriteOperationError::ServerConnectionLost { .. }),
        "{:?}",
        failure.error
    );
    rig.assert_the_rest_stayed().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_clean_answer_given_while_the_share_is_out_is_not_believed() {
    // A mount that went away with its share: the folder isn't there, so only its name was judged.
    let rig = rig_where("agent-check-by-name", |check| {
        check.while_out = Grounds::NONE;
        check.gives_up_at_once = true;
    })
    .await;

    rig.run().await.expect_err("the share stayed away");

    rig.assert_the_rest_stayed().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_protected_folder_left_out_counts_every_file_in_it() {
    let rig = rig_where("agent-check-counts", |check| {
        check.private = Some("/trip/c");
        check.drops_at = "nowhere";
    })
    .await;

    rig.run().await.expect("the rest moves");

    let left = rig.state.skips.snapshot();
    assert_eq!(left.total, 1);
    assert_eq!(left.items[0].path, "/trip/c");
    assert_eq!(
        (left.items[0].whole_folder, left.items[0].files_inside),
        (true, Some(4))
    );
    let completes = rig.events.complete.lock_ignore_poison();
    assert_eq!((completes[0].files_processed, completes[0].files_skipped), (FILES, 4));
    assert_eq!(rig.state.endings.not_done(WriteOperationType::Move), Some(4));
}
