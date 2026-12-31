//! "Move the rest" pressed while the right it lacked is still missing (#261), on both engines: it does the others
//! and stops as the first run did, with the reason and the button. ❗ Only for an original that a missing right
//! kept: one that differs from its copy, or is in doubt, ends as ever, and stays.

use std::collections::HashSet;
use std::sync::Mutex;

use super::*;
use crate::brought_before::is_a_missing_right;
use crate::types::{LifecycleStatus, OperationSnapshot, RetryOutcome};
use cmdr_fs::app_path::AppPath;

/// A server that lets nothing go from the folders `closed` names.
struct Closing {
    inner: Arc<dyn Volume>,
    closed: Arc<Mutex<HashSet<String>>>,
}

impl Closing {
    fn refusal(&self, path: &AppPath) -> Option<VolumeError> {
        let path = path.wire().into_owned();
        let closed = self.closed.lock_ignore_poison();
        let is_in = closed.iter().any(|folder| path.starts_with(&format!("{folder}/")));
        is_in.then_some(VolumeError::PermissionDenied {
            path,
            raw_os_error: None,
        })
    }
}

type Answer<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

crate::forward_volume_methods!(impl Volume for Closing, inner => every_other_method {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn delete<'a>(&'a self, path: &'a AppPath) -> Answer<'a, Result<(), VolumeError>> {
        match self.refusal(path) {
            Some(refusal) => Box::pin(async { Err(refusal) }),
            None => self.inner.delete(path),
        }
    }
    fn delete_files<'a>(&'a self, paths: &'a [AppPathBuf]) -> Answer<'a, Vec<Result<(), VolumeError>>> {
        Box::pin(async move {
            let mut answers = Vec::new();
            for path in paths {
                answers.push(self.delete(path).await);
            }
            answers
        })
    }
});

/// `cut` with `a`, `b`, and `c`, and `closed/d`, `closed/e`, and `closed/in/f`, which nothing may leave.
struct Refused {
    rig: Rig,
    closed: Arc<Mutex<HashSet<String>>>,
    run: Pasted,
}

const IN_CLOSED: [&str; 3] = ["closed/d", "closed/e", "closed/in/f"];

impl Refused {
    /// Its first run is over: it stopped at `closed`. `None` where the test can't take a right away.
    async fn stopped(between: Between) -> Option<Self> {
        let journaled = Journaled::with(|engine| {
            let engine = engine.carrying_on_past_failures();
            match between {
                Between::Disks => engine.items_on_another_disk(|_| true),
                Between::Servers => engine,
            }
        });
        if between == Between::Disks && !can_close() {
            return None;
        }
        let mut rig = Rig::on(journaled, between).await;
        rig.whole_folder = true;
        for name in IN_CLOSED {
            rig.write(&format!("cut/{name}.txt"), "mine", BEFORE).await;
        }
        let closed = Arc::default();
        let one_by_one = FaultyVolume::wrapping(Arc::clone(&rig.src)).with_max_concurrent_ops(1);
        let closing = Closing {
            inner: one_by_one.arc(),
            closed: Arc::clone(&closed),
        };
        let volumes = rig.journaled.engine.volumes();
        volumes.register(&test_volume_id("src"), Arc::new(closing) as Arc<dyn Volume>);
        set_closed(&rig, &closed, true);
        let run = rig.paste_with("to", None, OnAsk::Cancels).await;
        let this = Self { rig, closed, run };
        assert!(this.last_stop(1).is_some_and(|error| is_a_missing_right(&error)));
        for name in IN_CLOSED {
            assert_eq!(
                this.places_of(name).await,
                (true, true),
                "{between:?}: {name} is in both"
            );
        }
        Some(this)
    }

    /// The error of run number `nth`. `None` when that one didn't end in one.
    fn last_stop(&self, nth: usize) -> Option<WriteOperationError> {
        let errors = self.run.events.errors.lock_ignore_poison();
        errors.get(nth - 1).map(|event| event.error.clone())
    }

    /// Whether `name` is at its old place, and at its new one.
    async fn places_of(&self, name: &str) -> (bool, bool) {
        let old = self.rig.read(&format!("cut/{name}.txt")).await;
        let new = self.rig.read(&format!("to/cut/{name}.txt")).await;
        (old.is_some(), new.is_some())
    }

    /// Presses the button of `id` and waits for its end, the `nth` one. The rest's id.
    async fn press(&self, id: &OperationId, nth: usize) -> OperationId {
        let engine = &self.rig.journaled.engine;
        let started = engine.retry_failed_operation(id).await.expect("it isn't refused");
        let RetryOutcome::Started { operation_id } = started else {
            panic!("❗ {:?}: nothing started", self.rig.between);
        };
        let is_over = || {
            let settled = self.run.events.settled.lock_ignore_poison().len();
            settled == nth && engine.live_operation_ids().is_empty()
        };
        wait_until_async(BUDGET, "the rest settles", is_over).await;
        OperationId::from_wire(operation_id)
    }

    fn row(&self, id: &OperationId) -> Option<OperationSnapshot> {
        let listed = self.rig.journaled.engine.list_operations();
        listed.into_iter().find(|row| row.operation_id == id.as_str())
    }

    fn open(&self) {
        set_closed(&self.rig, &self.closed, false);
    }
}

impl Drop for Refused {
    fn drop(&mut self) {
        // Or the test's folder can't be cleared away.
        self.open();
    }
}

/// Whether this test can take a right away: root has them all, and Windows has none on a folder that would do.
fn can_close() -> bool {
    cfg!(unix) && !cmdr_fs::testing::is_root()
}

/// Takes the right to change `cut/closed` and what's in it away, or gives it back.
fn set_closed(rig: &Rig, on_server: &Mutex<HashSet<String>>, is_closed: bool) {
    if rig.between == Between::Servers {
        let mut on_server = on_server.lock_ignore_poison();
        on_server.clear();
        if is_closed {
            on_server.insert("/cut/closed".to_owned());
        }
        return;
    }
    for folder in ["cut/closed", "cut/closed/in"] {
        close(&rig.native(folder), is_closed);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pressed_too_early_it_does_the_others_and_stops_for_the_same_reason_with_the_button() {
    for between in BOTH {
        let Some(refused) = Refused::stopped(between).await else {
            continue;
        };
        let mut last = refused.run.id.clone();
        // However often.
        for nth in [2, 3] {
            last = refused.press(&last, nth).await;

            let error = refused.last_stop(nth).expect("❗ it stops as the first run did");
            assert!(is_a_missing_right(&error), "❗ {between:?}: {error:?}");
            assert!(
                refused.run.events.complete.lock_ignore_poison().is_empty(),
                "❗ {between:?}"
            );
            for name in ["a", "b", "c"] {
                assert_eq!(refused.places_of(name).await, (false, true), "❗ {between:?}: {name}");
            }
            for name in IN_CLOSED {
                assert_eq!(refused.places_of(name).await, (true, true), "❗ {between:?}: {name}");
            }
            let row = refused.row(&last).expect("❗ its row stays");
            assert!(
                row.can_retry && row.status == LifecycleStatus::Failed,
                "❗ {between:?}: {row:?}"
            );
            let tally = row.not_transferred.and_then(|list| list.tally).expect("its numbers");
            assert_eq!(
                tally.brought_before + tally.in_both_places,
                3,
                "❗ {between:?}: {tally:?}"
            );
            assert!(tally.stopped_midway(true), "{between:?}: {tally:?}");
        }

        refused.open();
        refused.press(&last, 4).await;

        let done = refused.run.events.complete.lock_ignore_poison().len();
        assert_eq!(done, 1, "❗ {between:?}: with its right back it goes through");
        for name in IN_CLOSED {
            assert_eq!(refused.places_of(name).await, (false, true), "❗ {between:?}: {name}");
        }
    }
}

/// Loose files, whose folder nobody picked.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_picked_file_that_may_not_go_stops_the_rest_too() {
    for between in BOTH {
        let Some(mut refused) = Refused::stopped(between).await else {
            continue;
        };
        refused.open();
        refused.press(&refused.run.id, 2).await;
        for name in ["a", "b", "c"] {
            refused.rig.write(&format!("cut/{name}.txt"), "mine", BEFORE).await;
        }
        refused.rig.whole_folder = false;
        refused.rig.remove("other/b.txt").await;
        let set = |is_closed: bool| match between {
            Between::Servers if is_closed => drop(refused.closed.lock_ignore_poison().insert("/cut".to_owned())),
            Between::Servers => refused.closed.lock_ignore_poison().clear(),
            Between::Disks => close(&refused.rig.native("cut"), is_closed),
        };
        set(true);
        let run = refused.rig.paste_with("other", None, OnAsk::Cancels).await;
        let engine = &refused.rig.journaled.engine;
        assert!(
            engine.kept_operation(&run.id).is_some_and(|row| row.can_retry),
            "{between:?}"
        );

        let RetryOutcome::Started { operation_id } = engine.retry_failed_operation(&run.id).await.expect("it starts")
        else {
            panic!("❗ {between:?}: nothing started");
        };
        wait_until_async(BUDGET, "the rest settles", || engine.live_operation_ids().is_empty()).await;
        set(false);

        let row = engine.kept_operation(&OperationId::from_wire(operation_id));
        let row = row.expect("❗ its row stays");
        assert!(
            row.can_retry && row.error.as_ref().is_some_and(is_a_missing_right),
            "❗ {row:?}"
        );
        for name in ["a", "b", "c"] {
            assert!(
                refused.rig.read(&format!("cut/{name}.txt")).await.is_some(),
                "❗ {name}"
            );
        }
    }
}

fn close(folder: &std::path::Path, is_closed: bool) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = if is_closed { 0o555 } else { 0o755 };
        // Gone once all of it moved.
        let _ = std::fs::set_permissions(folder, std::fs::Permissions::from_mode(mode));
    }
    #[cfg(not(unix))]
    let _ = (folder, is_closed);
}

/// ❗ Two files that differ stay whatever their folder allows, and that's no reason to stop.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_original_that_differs_from_its_copy_is_no_missing_right() {
    for between in BOTH {
        let Some(refused) = Refused::stopped(between).await else {
            continue;
        };
        for name in IN_CLOSED {
            refused.rig.write(&format!("to/cut/{name}.txt"), "ours", BEFORE).await;
        }

        refused.press(&refused.run.id, 2).await;

        assert_eq!(
            refused.last_stop(2).map(|error| format!("{error:?}")),
            None,
            "❗ {between:?}"
        );
        let done = refused.run.events.complete.lock_ignore_poison().first().cloned();
        assert_eq!(done.expect("it ends as ever").files_brought_before, 3, "{between:?}");
        for name in IN_CLOSED {
            assert_eq!(refused.places_of(name).await, (true, true), "❗ {between:?}: {name}");
        }

        // With one more that only the right keeps, it stops, and the ones that differ stay all the same.
        let Some(mixed) = Refused::stopped(between).await else {
            continue;
        };
        mixed.rig.write("to/cut/closed/d.txt", "ours", BEFORE).await;
        let rest = mixed.press(&mixed.run.id, 2).await;
        assert!(
            mixed.last_stop(2).is_some_and(|error| is_a_missing_right(&error)),
            "❗ {between:?}"
        );
        mixed.open();
        mixed.press(&rest, 3).await;
        assert_eq!(
            mixed.places_of("closed/d").await,
            (true, true),
            "❗ {between:?}: it differs"
        );
        assert_eq!(mixed.places_of("closed/e").await, (false, true), "{between:?}");
    }
}
