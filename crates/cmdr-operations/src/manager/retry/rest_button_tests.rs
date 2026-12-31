//! "Move the rest" after a Cancel and after a missing right (#261), on both engines: it does what it does after
//! any other stop. ❗ Most cells are one where no button may be, or where it has to leave a file alone.

use super::*;
use crate::brought_before::is_a_missing_right;
use crate::testing::TestOperations;
use crate::types::{LifecycleStatus, OperationSnapshot, RetryOutcome, TransferTally};

impl Rig {
    /// One whose engine goes on past a file that fails, as the app's does.
    async fn as_the_app(between: Between) -> Self {
        let journaled = Journaled::with(|engine| {
            let engine = engine.carrying_on_past_failures();
            match between {
                Between::Disks => engine.items_on_another_disk(|_| true),
                Between::Servers => engine,
            }
        });
        Self::on(journaled, between).await
    }

    /// The first run, canceled when it asks about `b`, which then goes out of the way.
    async fn canceled_run(&self) -> Pasted {
        self.run_until(OnAsk::Cancels).await
    }

    async fn run_until(&self, on_ask: OnAsk) -> Pasted {
        let run = self.paste_with("to", None, on_ask).await;
        assert_eq!(run.asked, ["b.txt"], "{:?}", self.between);
        self.remove("to/b.txt").await;
        run
    }

    /// The file of the cut folder that's taken up last, so a question about it finds the others landed: by name, but
    /// for a move between disks, which goes by the order its disk lists the staged folder in.
    fn the_last_to_land(&self) -> String {
        if self.between == Between::Servers || !self.is_move {
            return "c.txt".to_owned();
        }
        let staged = self.native("staged-as-the-move-does");
        std::fs::create_dir(&staged).expect("mkdir");
        for name in ["a.txt", "b.txt", "c.txt"] {
            std::fs::write(staged.join(name), "mine").expect("write");
        }
        let last = std::fs::read_dir(&staged)
            .expect("it lists")
            .last()
            .expect("it has files");
        let last = last.expect("an entry").file_name().into_string().expect("text");
        std::fs::remove_dir_all(&staged).expect("it goes");
        last
    }

    fn kept(&self, run: &Pasted) -> Option<OperationSnapshot> {
        self.journaled.engine.kept_operation(&run.id)
    }

    fn offers_the_rest(&self, run: &Pasted) -> bool {
        self.kept(run).is_some_and(|row| row.can_retry)
    }

    async fn press(&self, id: &OperationId) -> RetryOutcome {
        let outcome = self.journaled.engine.retry_failed_operation(id).await;
        outcome.expect("it isn't refused")
    }

    /// Presses the button of `run`, and waits for the rest's end. Its id.
    async fn takes_the_rest(&self, run: &Pasted) -> OperationId {
        let RetryOutcome::Started { operation_id } = self.press(&run.id).await else {
            panic!("❗ {:?}: nothing started", self.between);
        };
        self.ends(run, 2).await;
        OperationId::from_wire(operation_id)
    }

    /// Waits until `runs` of them are over.
    async fn ends(&self, run: &Pasted, runs: usize) {
        wait_until_async(BUDGET, "the rest settles", || {
            run.events.settled.lock_ignore_poison().len() == runs
        })
        .await;
        let engine = &self.journaled.engine;
        wait_until_async(BUDGET, "it leaves the queue", || engine.live_operation_ids().is_empty()).await;
    }

    /// Every file is at its new place, and only a copy's is at its old one too.
    async fn assert_all_there(&self) {
        for name in ["a.txt", "b.txt", "c.txt"] {
            let cell = format!("{:?}, move: {}, {name}", self.between, self.is_move);
            let landed = self.read(&format!("to/{name}")).await;
            assert_eq!(landed.as_deref(), Some("mine"), "❗ {cell}");
            let original = self.read(&format!("cut/{name}")).await;
            assert_eq!(original.is_none(), self.is_move, "❗ {cell}");
        }
    }

    /// Whether a paste of the same cut would go on from `run`, as the clipboard asks.
    fn a_paste_goes_on_from(&self, run: &Pasted) -> (bool, Option<OperationId>) {
        let (from, to) = match self.between {
            Between::Disks => ("root", "root"),
            Between::Servers => ("src", "dst"),
        };
        let ends = Ends {
            source: test_volume_id(from),
            destination: test_volume_id(to),
            folder: self.app("to").wire().into_owned(),
        };
        let mut config = VolumeCopyConfig::default();
        config.landed_before.go_on_from(Some(run.id.clone()));
        let (config, claimed) = self.journaled.engine.going_on(config, &ends);
        (config.landed_before.all.is_some(), claimed)
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn after_a_cancel_the_rest_starts_once_asks_nothing_and_finishes_every_file() {
    for between in BOTH {
        for is_move in [true, false] {
            let mut rig = Rig::as_the_app(between).await;
            rig.is_move = is_move;
            let run = rig.canceled_run().await;
            assert!(rig.a_is_in_both().await, "{between:?}");
            let row = rig.kept(&run).expect("❗ its way on");
            assert!(row.can_retry && row.status == LifecycleStatus::Cancelled, "{row:?}");
            let listed = rig.journaled.engine.list_operations();
            assert!(listed.is_empty(), "❗ a cancel is no row in the queue: {listed:?}");

            rig.takes_the_rest(&run).await;

            assert_eq!(
                asked_about(&run.events),
                ["b.txt"],
                "❗ {between:?}: only the first run asked"
            );
            rig.assert_all_there().await;
            assert!(rig.kept(&run).is_none(), "❗ {between:?}");
            assert!(matches!(rig.press(&run.id).await, RetryOutcome::NothingToRetry));
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_presses_at_once_start_one_job() {
    for between in BOTH {
        let rig = Rig::as_the_app(between).await;
        let run = rig.canceled_run().await;

        let presses = tokio::join!(rig.press(&run.id), rig.press(&run.id));

        let started = [&presses.0, &presses.1].map(|outcome| matches!(outcome, RetryOutcome::Started { .. }));
        assert_eq!(started.iter().filter(|started| **started).count(), 1, "❗ {presses:?}");
        rig.ends(&run, 2).await;
        rig.assert_all_there().await;
    }
}

/// Nothing but the bytes tells the two apart.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_rest_after_a_cancel_takes_no_original_whose_copy_differs() {
    for between in BOTH {
        let rig = Rig::as_the_app(between).await;
        let run = rig.canceled_run().await;
        rig.write("to/a.txt", "else", BEFORE).await;

        rig.takes_the_rest(&run).await;

        assert_eq!(rig.read("cut/a.txt").await.as_deref(), Some("mine"), "❗ {between:?}");
        assert_eq!(rig.read("to/a.txt").await.as_deref(), Some("else"), "❗ {between:?}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_rest_after_a_rollback_or_in_doubt() {
    for between in BOTH {
        for (cell, on_ask) in [
            ("a rollback", OnAsk::RollsBack),
            ("an unconfirmed write", OnAsk::CancelsInDoubt),
        ] {
            let rig = Rig::as_the_app(between).await;
            let run = rig.paste_with("to", None, on_ask).await;
            assert!(rig.kept(&run).is_none(), "❗ {between:?}: {cell}");
            assert!(matches!(rig.press(&run.id).await, RetryOutcome::NothingToRetry));
        }
    }
}

/// A Stop during the rollback leaves everything where it landed. ❗ The person had asked for it to go back.
#[test]
fn a_rollback_that_was_stopped_is_still_known() {
    for (presses, was_asked) in [([true, false], true), ([false, true], false)] {
        let engine = TestOperations::new();
        let state = engine.new_state();
        let _registered = engine.register_state("asked", Arc::clone(&state));
        for rollback in presses {
            engine.cancel_write_operation(&OperationId::from_wire("asked"), rollback);
        }
        assert_eq!(state.was_asked_to_roll_back(), was_asked, "❗ {presses:?}");
    }
}

/// It asked about its first file, so there's no rest: the job is whole.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_rest_of_a_job_that_did_nothing() {
    for between in BOTH {
        let rig = Rig::as_the_app(between).await;
        rig.write("to/a.txt", "theirs", BEFORE).await;
        let run = rig.paste_with("to", None, OnAsk::Cancels).await;
        assert_eq!(run.asked, ["a.txt"], "{between:?}");
        assert!(!rig.offers_the_rest(&run), "❗ {between:?}");
    }
}

#[test]
fn only_a_job_with_something_left_stopped_midway() {
    let tally = |done, in_both_places, skipped, brought_before, not_reached| TransferTally {
        total: 10,
        done,
        in_both_places,
        skipped,
        brought_before,
        not_transferred: 0,
        not_sure: 0,
        not_reached,
        bytes: 0,
        nothing_moved: false,
        goes_on: false,
        elapsed_ms: None,
    };
    for (cell, tally, of_a_move, of_a_copy) in [
        ("nothing done", tally(0, 0, 0, 0, 10), false, false),
        ("all done", tally(10, 0, 0, 0, 0), false, false),
        ("all done or skipped", tally(7, 0, 3, 0, 0), false, false),
        ("some not reached", tally(7, 0, 0, 0, 3), true, true),
        ("all in both places", tally(0, 10, 0, 0, 0), true, true),
        ("the rest came before", tally(7, 0, 0, 3, 0), true, false),
    ] {
        assert_eq!(tally.stopped_midway(true), of_a_move, "❗ a move, {cell}");
        assert_eq!(tally.stopped_midway(false), of_a_copy, "❗ a copy, {cell}");
    }
    for (cell, tally, has_rest) in [
        ("nothing done", tally(0, 0, 0, 0, 10), true),
        ("all done", tally(10, 0, 0, 0, 0), false),
    ] {
        let rest = TransferTally { goes_on: true, ..tally };
        assert_eq!(rest.stopped_midway(true), has_rest, "❗ the rest of a job, {cell}");
        assert_eq!(rest.stopped_midway(false), has_rest, "❗ the rest of a job, {cell}");
    }
}

/// ❗ The same id, served by another volume.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_rest_once_a_drive_was_registered_anew() {
    for between in BOTH {
        let rig = Rig::as_the_app(between).await;
        let run = rig.canceled_run().await;
        assert!(rig.offers_the_rest(&run), "{between:?}");
        match between {
            Between::Disks => rig.journaled.engine.register_local_root(),
            Between::Servers => rig.serve_the_destination(),
        }

        assert!(!rig.offers_the_rest(&run), "❗ {between:?}");
        assert!(matches!(rig.press(&run.id).await, RetryOutcome::NothingToRetry));
        assert!(rig.a_is_in_both().await, "❗ {between:?}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agents_canceled_job_offers_no_rest() {
    for between in BOTH {
        for initiator in [Initiator::Agent, Initiator::AiClient, Initiator::AgentEdited] {
            let mut rig = Rig::as_the_app(between).await;
            rig.initiator = initiator;
            let run = rig.canceled_run().await;
            assert!(rig.kept(&run).is_none(), "❗ {between:?}, {initiator:?}");
        }
    }
}

/// While the button's job runs, and after it, ⌘V has nothing to go on from: it asks. And the other way round.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_clipboard_and_the_button_never_both_take_the_rest() {
    for between in BOTH {
        let rig = Rig::as_the_app(between).await;
        let run = rig.canceled_run().await;
        rig.takes_the_rest(&run).await;
        assert!(!rig.a_paste_goes_on_from(&run).0, "❗ {between:?}: the button took it");

        let rig = Rig::as_the_app(between).await;
        let run = rig.canceled_run().await;
        let (knows, claimed) = rig.a_paste_goes_on_from(&run);
        assert!(knows, "{between:?}");
        assert!(
            matches!(rig.press(&run.id).await, RetryOutcome::NothingToRetry),
            "❗ {between:?}"
        );
        // The paste was refused, so the button has it again.
        rig.journaled.engine.went_on(claimed.as_ref(), None);
        assert!(rig.offers_the_rest(&run), "{between:?}");
        let pasted = rig.paste("to", Some(run.id.clone())).await;
        assert!(pasted.done.is_some() && pasted.asked.is_empty(), "{between:?}");
        assert!(rig.kept(&run).is_none(), "❗ {between:?}: the paste took it");
        assert!(matches!(rig.press(&run.id).await, RetryOutcome::NothingToRetry));
        rig.assert_all_there().await;
    }
}

/// The rest stopped in turn: the cut's next paste goes on from what both brought, and the rest has a button too.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rest_that_stopped_hands_on_what_both_brought() {
    for between in BOTH {
        let rig = Rig::as_the_app(between).await;
        let run = rig.canceled_run().await;
        rig.write("to/c.txt", "theirs", BEFORE).await;
        let RetryOutcome::Started { operation_id } = rig.press(&run.id).await else {
            panic!("it starts");
        };
        wait_until_async(BUDGET, "it asks about c", || asked_about(&run.events).len() == 2).await;
        assert!(!rig.a_paste_goes_on_from(&run).0, "❗ {between:?}: it's under way");
        let rest = OperationId::from_wire(operation_id);
        rig.journaled.engine.cancel_write_operation(&rest, false);
        rig.ends(&run, 2).await;
        rig.remove("to/c.txt").await;
        let kept = rig.journaled.engine.kept_operation(&rest);
        assert!(kept.is_some_and(|row| row.can_retry), "{between:?}");

        let pasted = rig.paste("to", Some(run.id.clone())).await;

        assert!(pasted.asked.is_empty(), "❗ {between:?}: {:?}", pasted.asked);
        rig.assert_all_there().await;
        assert!(rig.journaled.engine.kept_operation(&rest).is_none(), "❗ {between:?}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn undoing_a_canceled_move_and_its_rest_loses_nothing() {
    for between in BOTH {
        for order in [&[1, 0][..], &[0, 1], &[0], &[1]] {
            let cell = format!("{between:?}, undoing {order:?}");
            let rig = Rig::as_the_app(between).await;
            let run = rig.canceled_run().await;
            let rest = rig.takes_the_rest(&run).await;
            rig.journaled.log.writer().flush_blocking().expect("the journal drains");
            let ids = [run.id.clone(), rest];

            for undone in order {
                rig.journaled.undo(&ids[*undone]).await;
            }

            for name in ["a.txt", "b.txt", "c.txt"] {
                let home = rig.read(&format!("cut/{name}")).await;
                let landed = rig.read(&format!("to/{name}")).await;
                assert!(home.is_some() || landed.is_some(), "❗ {cell}: {name}");
                if order.contains(&1) {
                    assert_eq!(home.as_deref(), Some("mine"), "❗ {cell}: {name}");
                }
            }
        }
    }
}

/// `a` and `c` land, and the server won't let `c` go, as in a folder the person may only read: the move stops
/// with it in both places.
async fn stopped_by_a_missing_right(initiator: Initiator) -> (Rig, Pasted) {
    let mut rig = Rig::as_the_app(Between::Servers).await;
    rig.initiator = initiator;
    let refused = VolumeError::PermissionDenied {
        path: "/cut/c.txt".to_owned(),
        raw_os_error: None,
    };
    let src = FaultyVolume::wrapping(Arc::clone(&rig.src)).with_max_concurrent_ops(1);
    let src = src.failing_call_at(FaultyOp::Delete, "/cut/c.txt", 1, refused);
    let volumes = rig.journaled.engine.volumes();
    volumes.register(&test_volume_id("src"), src.arc() as Arc<dyn Volume>);
    rig.remove("to/b.txt").await;
    let run = rig.paste_with("to", None, OnAsk::Cancels).await;
    let stopped = run.events.errors.lock_ignore_poison().first().cloned();
    let error = stopped.expect("it stopped").error;
    assert!(is_a_missing_right(&error), "{error:?}");
    assert!(rig.read("cut/c.txt").await.is_some() && rig.read("to/c.txt").await.is_some());
    (rig, run)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn after_a_missing_right_the_rest_finishes_what_is_in_both_places() {
    let (rig, run) = stopped_by_a_missing_right(Initiator::User).await;
    let row = rig.kept(&run).expect("its row stays");
    assert!(row.can_retry && row.status == LifecycleStatus::Failed, "{row:?}");

    rig.takes_the_rest(&run).await;

    rig.assert_all_there().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_missing_right_offers_no_rest_of_an_agents_job_or_past_a_new_drive() {
    let (rig, run) = stopped_by_a_missing_right(Initiator::Agent).await;
    assert!(!rig.offers_the_rest(&run), "❗ an agent's");

    let (rig, run) = stopped_by_a_missing_right(Initiator::User).await;
    rig.serve_the_destination();
    assert!(!rig.offers_the_rest(&run), "❗ the drive came back as another");
    let listed = rig.journaled.engine.list_operations();
    assert!(!listed[0].can_retry, "❗ nor on its row");
    assert!(matches!(rig.press(&run.id).await, RetryOutcome::NothingToRetry));
    assert!(rig.read("cut/c.txt").await.is_some(), "❗");
}

/// A row's Retry and ⌘V are the same two roads as after a Cancel.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_paste_takes_the_rest_from_a_stopped_row() {
    let (rig, run) = stopped_by_a_missing_right(Initiator::User).await;

    let pasted = rig.paste("to", Some(run.id.clone())).await;

    assert!(pasted.done.is_some() && pasted.asked.is_empty(), "{:?}", pasted.asked);
    assert!(!rig.offers_the_rest(&run), "❗");
    assert!(matches!(rig.press(&run.id).await, RetryOutcome::NothingToRetry));
}

/// The hands-on test: a folder on a disk with one in it that takes no change.
#[cfg(unix)] // Windows has no such right on a folder that a test can take away.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn on_a_disk_the_rest_finishes_a_read_only_folder_once_it_takes_changes() {
    use std::os::unix::fs::PermissionsExt;
    if cmdr_fs::testing::is_root() {
        return; // Nothing is read-only to root.
    }
    let mut rig = Rig::as_the_app(Between::Disks).await;
    rig.whole_folder = true;
    for name in ["d", "e", "f"] {
        rig.write(&format!("cut/closed/{name}.txt"), "mine", BEFORE).await;
    }
    let closed = rig.native("cut/closed");
    let set = |mode: u32| {
        std::fs::set_permissions(&closed, std::fs::Permissions::from_mode(mode)).expect("its rights");
    };
    set(0o555);
    let run = rig.paste_with("to", None, OnAsk::Cancels).await;
    let error = run.events.errors.lock_ignore_poison().first().cloned();
    let row = rig.kept(&run).expect("its row stays");
    set(0o755);
    let error = error.expect("it stopped").error;
    assert!(is_a_missing_right(&error) && row.can_retry, "{error:?}, {row:?}");
    let tally = row.not_transferred.and_then(|list| list.tally).expect("its numbers");
    assert!(tally.in_both_places > 0 && tally.stopped_midway(true), "{tally:?}");

    rig.takes_the_rest(&run).await;

    assert!(!rig.native("cut").exists(), "❗ all of it moved");
    for path in ["a", "b", "c", "closed/d", "closed/e", "closed/f"] {
        let landed = rig.read(&format!("to/cut/{path}.txt")).await;
        assert_eq!(landed.as_deref(), Some("mine"), "❗ {path}");
    }
}

/// ❗ Between the paste's look at the record and its claim, the press started and the rest was done.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_paste_that_looked_before_the_press_claims_nothing_after_it() {
    for between in BOTH {
        let rig = Rig::as_the_app(between).await;
        let run = rig.canceled_run().await;
        let manager = rig.journaled.engine.manager();
        let (looked_at, _) = manager.stopped_move(&run.id).expect("its record");

        rig.takes_the_rest(&run).await;

        assert!(
            !manager.claims_the_rest(&looked_at),
            "❗ {between:?}: the button took it"
        );
    }
}

/// Closing the dialog drops the row while its rest is starting, or while a paste has it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rest_that_is_starting_stays_taken_once_its_row_is_dismissed() {
    let (rig, run) = stopped_by_a_missing_right(Initiator::User).await;
    let (knows, claimed) = rig.a_paste_goes_on_from(&run);
    assert!(knows);

    rig.journaled.engine.dismiss_failed_operations(Some(&run.id));

    assert!(!rig.a_paste_goes_on_from(&run).0, "❗ one job, started once");
    rig.journaled.engine.went_on(claimed.as_ref(), None);
    assert!(rig.a_paste_goes_on_from(&run).0, "it was refused, so it's there again");
}

/// Presses the button of `run`, and cancels the rest before it got to anything. Its id.
async fn stopped_at_once(rig: &Rig, run: &Pasted, id: &OperationId, runs: usize) -> OperationId {
    let RetryOutcome::Started { operation_id } = rig.press(id).await else {
        panic!(
            "❗ {:?}: nothing started, move: {}, folder: {}, asked: {:?}",
            rig.between,
            rig.is_move,
            rig.whole_folder,
            asked_about(&run.events)
        );
    };
    let rest = OperationId::from_wire(operation_id);
    rig.journaled.engine.cancel_write_operation(&rest, false);
    rig.ends(run, runs).await;
    rest
}

/// ❗ A rest that stopped before it did anything is no first run: files are in both places still, so it says so
/// and has the button, however often.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rest_canceled_at_once_leaves_the_way_on_and_says_what_is_there() {
    for between in BOTH {
        for (is_move, whole_folder) in [(true, false), (true, true), (false, false), (false, true)] {
            let cell = format!("{between:?}, move: {is_move}, folder: {whole_folder}");
            let mut rig = Rig::as_the_app(between).await;
            (rig.is_move, rig.whole_folder) = (is_move, whole_folder);
            let (into, clash) = match whole_folder {
                true => ("to/cut", rig.the_last_to_land()),
                false => ("to", "b.txt".to_owned()),
            };
            rig.write(&format!("{into}/{clash}"), "theirs", BEFORE).await;
            let run = rig.paste_with("to", None, OnAsk::Cancels).await;
            rig.remove(&format!("{into}/{clash}")).await;

            let second = stopped_at_once(&rig, &run, &run.id, 2).await;
            let third = stopped_at_once(&rig, &run, &second, 3).await;

            let kept = rig.journaled.engine.kept_operation(&third);
            assert!(kept.is_some_and(|row| row.can_retry), "❗ {cell}");
            let canceled = run.events.cancelled.lock_ignore_poison().clone();
            assert!(!canceled[0].rollback.goes_on, "{cell}: the first run");
            for canceled in &canceled[1..] {
                assert!(canceled.rollback.goes_on, "❗ {cell}: {canceled:?}");
                let said = canceled.rollback.originals_still_in_place.is_some();
                assert_eq!(said, is_move, "❗ {cell}: {canceled:?}");
            }
            assert!(
                matches!(rig.press(&third).await, RetryOutcome::Started { .. }),
                "{cell}"
            );
            rig.ends(&run, 4).await;
            assert_eq!(asked_about(&run.events), [clash], "❗ {cell}: only the first run asked");
            for name in ["a.txt", "b.txt", "c.txt"] {
                let landed = rig.read(&format!("{into}/{name}")).await;
                assert_eq!(landed.as_deref(), Some("mine"), "❗ {cell}: {name}");
                let original = rig.read(&format!("cut/{name}")).await;
                assert_eq!(original.is_none(), is_move, "❗ {cell}: {name}");
            }
        }
    }
}

/// A folder's rest that asks about a file of it, on a disk while everything is staged still.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folders_rest_canceled_at_a_question_says_that_copies_are_there() {
    for between in BOTH {
        let mut rig = Rig::as_the_app(between).await;
        rig.whole_folder = true;
        let clash = rig.the_last_to_land();
        let landed = if clash == "a.txt" { "b.txt" } else { "a.txt" };
        rig.write(&format!("to/cut/{clash}"), "theirs", BEFORE).await;
        let run = rig.paste_with("to", None, OnAsk::Cancels).await;
        rig.remove(&format!("to/cut/{clash}")).await;
        // Somebody saved over the one that landed, so the rest asks about it.
        rig.write(&format!("to/cut/{landed}"), "theirs", BEFORE).await;
        let RetryOutcome::Started { operation_id } = rig.press(&run.id).await else {
            panic!("it starts");
        };
        wait_until_async(BUDGET, "it asks again", || asked_about(&run.events).len() == 2).await;
        let rest = OperationId::from_wire(operation_id);
        rig.journaled.engine.cancel_write_operation(&rest, false);
        rig.ends(&run, 2).await;

        let said = run.events.cancelled.lock_ignore_poison()[1]
            .rollback
            .originals_still_in_place;
        let files = said
            .and_then(|said| said.files)
            .expect("❗ it says what's in both places");
        assert_eq!((files.moved, files.left), (0, 3), "❗ {between:?}");
        let kept = rig.journaled.engine.kept_operation(&rest);
        assert!(kept.is_some_and(|row| row.can_retry), "❗ {between:?}");
    }
}

/// What happened to `a` between the Cancel and the press. ❗ Whatever it was, its bytes are still in a file of
/// their own after it, and nobody else's are gone.
#[cfg(unix)] // Making a symlink takes a privilege on Windows.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_press_loses_a_file_that_was_swapped_since_the_cancel() {
    use std::os::unix::fs::symlink;
    type Swap = fn(cut: &std::path::Path, landed: &std::path::Path);
    let swaps: [(&str, Swap); 7] = [
        ("the copy is gone", |_, landed| std::fs::remove_file(landed).unwrap()),
        ("the copy is a link to the original", |cut, landed| {
            std::fs::remove_file(landed).unwrap();
            symlink(cut, landed).unwrap();
        }),
        ("the copy is a hard link to the original", |cut, landed| {
            std::fs::remove_file(landed).unwrap();
            std::fs::hard_link(cut, landed).unwrap();
        }),
        ("the original is a link to the copy", |cut, landed| {
            std::fs::remove_file(cut).unwrap();
            symlink(landed, cut).unwrap();
        }),
        ("the copy is cut short, with its date", |_, landed| {
            let date = std::fs::metadata(landed).unwrap().modified().unwrap();
            std::fs::write(landed, "mi").unwrap();
            let file = std::fs::File::options().write(true).open(landed).unwrap();
            file.set_modified(date).unwrap();
        }),
        ("the copy is a folder", |_, landed| {
            std::fs::remove_file(landed).unwrap();
            std::fs::create_dir(landed).unwrap();
        }),
        ("the destination is a link to the source folder", |cut, landed| {
            let (from, to) = (cut.parent().unwrap(), landed.parent().unwrap());
            std::fs::remove_dir_all(to).unwrap();
            symlink(from, to).unwrap();
        }),
    ];
    for (cell, swap) in swaps {
        let rig = Rig::as_the_app(Between::Disks).await;
        let run = rig.canceled_run().await;
        let (cut, landed) = (rig.native("cut/a.txt"), rig.native("to/a.txt"));
        swap(&cut, &landed);

        // A refusal is as good as any other way to leave the files alone.
        if let Ok(RetryOutcome::Started { operation_id }) = rig.journaled.engine.retry_failed_operation(&run.id).await {
            let rest = OperationId::from_wire(operation_id);
            let is_over = || run.events.settled.lock_ignore_poison().len() == 2;
            wait_until_async(BUDGET, "the rest asks or ends", || {
                is_over() || asked_about(&run.events).len() > 1
            })
            .await;
            if !is_over() {
                rig.journaled.engine.cancel_write_operation(&rest, false);
            }
            rig.ends(&run, 2).await;
        }

        for name in ["a.txt", "b.txt", "c.txt"] {
            let whole = [format!("cut/{name}"), format!("to/{name}")].iter().any(|path| {
                let path = rig.native(path);
                let is_file = std::fs::symlink_metadata(&path).is_ok_and(|meta| meta.is_file());
                is_file && std::fs::read_to_string(&path).is_ok_and(|text| text == "mine")
            });
            assert!(whole, "❗ {cell}: {name}");
        }
    }
}
