//! A rest that's canceled while it still waits in the queue never began (#261): ❗ the button and the cut's next
//! paste are as they were before the press, for the job it was the rest of.

use super::*;
use crate::types::{LifecycleStatus, RetryOutcome};

/// How the first run ended, with `a` in both places.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum First {
    Canceled,
    /// With a row in the queue.
    Stopped,
}

/// Who asked for the rest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum By {
    TheButton,
    APaste,
}

/// A first run that's over, and another job that has its drives, so that whatever starts next waits.
struct Waiting {
    rig: Rig,
    run: Pasted,
    busy: OperationId,
}

impl Waiting {
    async fn after(first: First, between: Between) -> Self {
        let journaled = Journaled::with(|engine| {
            let engine = engine.carrying_on_past_failures();
            match between {
                Between::Disks => engine.items_on_another_disk(|_| true),
                Between::Servers => engine,
            }
        });
        let rig = Rig::on(journaled, between).await;
        let run = match first {
            First::Canceled => rig.paste_with("to", None, OnAsk::Cancels).await,
            First::Stopped => {
                rig.paste_with(
                    "to",
                    None,
                    OnAsk::StopsBecauseOf(WriteOperationError::DestinationFull { path: "/to".to_owned() }),
                )
                .await
            }
        };
        assert_eq!(run.asked, ["b.txt"], "{between:?}");
        let busy = rig.asks_about_b_in_other().await;
        rig.remove("to/b.txt").await;
        Self { rig, run, busy }
    }

    fn engine(&self) -> &crate::Operations {
        &self.rig.journaled.engine
    }

    /// Asks for the rest, and cancels it while it waits. Its id.
    async fn asked_for_and_canceled(&self, by: By, of: &OperationId) -> OperationId {
        let id = match by {
            By::TheButton => match self.engine().retry_failed_operation(of).await {
                Ok(RetryOutcome::Started { operation_id }) => OperationId::from_wire(operation_id),
                other => panic!("❗ {:?}: {other:?}", self.rig.between),
            },
            By::APaste => self.rig.starts_a_paste(Some(of.clone())).await,
        };
        let listed = self.engine().list_operations();
        let row = listed.iter().find(|row| row.operation_id == id.as_str());
        assert_eq!(row.map(|row| row.status), Some(LifecycleStatus::Queued), "it waits");
        assert!(!self.offers_the_rest(of), "❗ one job, started once");
        self.engine().cancel_operation(&id);
        id
    }

    fn offers_the_rest(&self, id: &OperationId) -> bool {
        self.engine().kept_operation(id).is_some_and(|row| row.can_retry)
    }

    /// Whether the queue has a row of `id` with a Retry.
    fn has_a_row(&self, id: &OperationId) -> bool {
        let listed = self.engine().list_operations();
        listed
            .iter()
            .any(|row| row.operation_id == id.as_str() && row.can_retry)
    }

    async fn lets_go(&self) {
        self.engine().cancel_operation(&self.busy);
        wait_until_async(BUDGET, "the drives are free", || {
            self.engine().live_operation_ids().is_empty()
        })
        .await;
    }
}

impl Rig {
    /// A move of `cut/b.txt` into `other`, which has another one: it holds its drives while it waits for an answer.
    async fn asks_about_b_in_other(&self) -> OperationId {
        let events = Arc::new(CollectorEventSink::new());
        let started = self.starts("other", vec![self.app("cut/b.txt")], None, &events).await;
        wait_until_async(BUDGET, "it asks", || !events.conflicts.lock_ignore_poison().is_empty()).await;
        started
    }

    async fn starts_a_paste(&self, first: Option<OperationId>) -> OperationId {
        let sources = ["a", "b", "c"]
            .map(|name| self.app(&format!("cut/{name}.txt")))
            .to_vec();
        self.starts("to", sources, first, &Arc::new(CollectorEventSink::new()))
            .await
    }

    async fn starts(
        &self,
        folder: &str,
        sources: Vec<AppPathBuf>,
        first: Option<OperationId>,
        events: &Arc<CollectorEventSink>,
    ) -> OperationId {
        let (from, to) = match self.between {
            Between::Disks => ("root", "root"),
            Between::Servers => ("src", "dst"),
        };
        let mut config = VolumeCopyConfig {
            conflict_resolution: ConflictResolution::Stop,
            ..VolumeCopyConfig::default()
        };
        config.landed_before.go_on_from(first);
        let (sink, into) = (Arc::clone(events), self.app(folder).wire().into_owned());
        let sink = sink as Arc<dyn OperationEventSink>;
        let (from, to) = (test_volume_id(from), test_volume_id(to));
        let engine = &self.journaled.engine;
        let started = engine.start_volume_move(sink, from, sources, to, into, config, Initiator::User, None);
        OperationId::from_wire(started.await.expect("it starts").operation_id)
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rest_canceled_while_it_waits_leaves_the_button_and_the_next_paste_as_they_were() {
    for between in BOTH {
        for first in [First::Canceled, First::Stopped] {
            for by in [By::TheButton, By::APaste] {
                let cell = format!("{between:?}, {first:?}, {by:?}");
                let waiting = Waiting::after(first, between).await;
                let run = waiting.run.id.clone();
                let had = (waiting.offers_the_rest(&run), waiting.has_a_row(&run));
                assert_eq!(had, (true, first == First::Stopped), "{cell}");

                // However often.
                let second = waiting.asked_for_and_canceled(by, &run).await;
                let third = waiting.asked_for_and_canceled(by, &run).await;

                let has = (waiting.offers_the_rest(&run), waiting.has_a_row(&run));
                assert_eq!(has, had, "❗ {cell}");
                for rest in [&second, &third] {
                    assert!(
                        waiting.offers_the_rest(rest),
                        "❗ {cell}: its own dialog asks by its own id"
                    );
                    assert!(!waiting.has_a_row(rest), "{cell}");
                }
                // The clipboard may name either: the job it stopped, or the one that never began.
                waiting.lets_go().await;
                let pasted = waiting.rig.paste("to", Some(third)).await;
                assert!(pasted.asked.is_empty(), "❗ {cell}: {:?}", pasted.asked);
                for name in ["a.txt", "b.txt", "c.txt"] {
                    let (old, new) = (format!("cut/{name}"), format!("to/{name}"));
                    assert_eq!(waiting.rig.read(&old).await, None, "❗ {cell}: {name}");
                    assert_eq!(
                        waiting.rig.read(&new).await.as_deref(),
                        Some("mine"),
                        "❗ {cell}: {name}"
                    );
                }
                assert!(!waiting.offers_the_rest(&run), "❗ {cell}: it's done");
            }
        }
    }
}

/// The button by the id of the rest that never began starts the one job there is.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_button_of_a_rest_that_never_began_starts_the_first_jobs_rest() {
    for between in BOTH {
        let waiting = Waiting::after(First::Canceled, between).await;
        let run = waiting.run.id.clone();
        let rest = waiting.asked_for_and_canceled(By::TheButton, &run).await;
        waiting.lets_go().await;

        let presses = tokio::join!(
            waiting.engine().retry_failed_operation(&rest),
            waiting.engine().retry_failed_operation(&run)
        );

        let started = [&presses.0, &presses.1].map(|press| matches!(press, Ok(RetryOutcome::Started { .. })));
        assert_eq!(
            started.iter().filter(|started| **started).count(),
            1,
            "❗ {between:?}: {presses:?}"
        );
        waiting.lets_go().await;
    }
}

/// ❗ One that began is over in its own right, however it ends: the job before it offers nothing any more.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rest_that_began_gives_nothing_back_to_the_job_before_it() {
    let waiting = Waiting::after(First::Stopped, Between::Servers).await;
    waiting.lets_go().await;
    let run = waiting.run.id.clone();
    let started = waiting.engine().retry_failed_operation(&run).await;
    assert!(matches!(started, Ok(RetryOutcome::Started { .. })), "{started:?}");
    waiting.lets_go().await;
    assert!(!waiting.offers_the_rest(&run) && !waiting.has_a_row(&run), "❗");
}
