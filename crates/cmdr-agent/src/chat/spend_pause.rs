//! The spend pause: a turn the user started stops between rounds once its estimated spend passes
//! the user's limit, and waits for "Keep going", Stop, or a higher limit.
//!
//! One [`PauseSlot`] per turn, created with the turn's cancel registration (`cancel.rs`), so the
//! `ask_cmdr_keep_going` command finds the running turn's slot by conversation the same way
//! `ask_cmdr_cancel` finds its token. A turn waits on its slot at the top of its loop, where no
//! model call or tool runs. All a paused turn may still spend is the refreshes that keep its prompt
//! cached (`runtime/keep_warm.rs`). Stop still ends it: the wait races the turn's cancel token.
//!
//! **Why a oneshot per pause, not a `Notify`.** A `Notify` keeps a permit for a waiter that
//! hasn't arrived, so a double-clicked "Keep going" would quietly pre-approve the NEXT pause. A
//! fresh channel per pause answers exactly the question on screen.

use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::Serialize;
use tokio::sync::{oneshot, watch};
use tokio_util::sync::CancellationToken;

use crate::from_app::from_app;
use cmdr_fs::ignore_poison::IgnorePoison;

/// How much one answer may spend before it asks, in estimated micro-USD: the user's
/// `askCmdr.spendPause`. `None` is "Never".
pub(crate) type SpendLimit = Option<i64>;

/// How a turn the user started pauses on spend: past `limit` (and each further multiple of it), it
/// waits on `slot`. `None` on [`super::runtime::TurnParams`] is a background turn, which nobody is
/// there to answer; "Never" is a `limit` of `None`, since the user may still change it mid-answer.
#[derive(Clone)]
pub struct SpendPause {
    /// The limit as it stands now ([`current_limit`]), and word of each change to it.
    pub limit: watch::Receiver<SpendLimit>,
    pub slot: Arc<PauseSlot>,
    /// What the wait tells time by, to know when the prompt cache expires.
    pub clock: WallClock,
}

impl SpendPause {
    /// Whether a turn that spent `spent` asks before its next round, under the limit as it stands
    /// now, when the user already let `approved` through.
    pub(crate) fn asks_at(&self, spent: i64, approved: i64) -> bool {
        self.limit
            .borrow()
            .is_some_and(|limit| spent >= next_pause_at(approved, limit))
    }
}

/// The time since some fixed point, counting while the computer sleeps. ❌ Never an `Instant` or
/// a tokio timer for a provider's deadline: both stand still during macOS sleep, so a cache that
/// expired hours ago would look fresh.
pub(crate) type WallClock = Arc<dyn Fn() -> Duration + Send + Sync>;

/// The real [`WallClock`]: the system time. Somebody setting it back costs at worst one late
/// refresh, which then ends the refreshing.
pub fn wall_clock() -> WallClock {
    Arc::new(|| SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default())
}

/// The one limit every running answer follows, so a change in Settings reaches the answer on screen
/// and not only the next message.
static LIMIT: LazyLock<watch::Sender<SpendLimit>> =
    LazyLock::new(|| watch::Sender::new(Some(from_app().settings.default_spend_pause)));

/// Re-read the limit from the settings file and tell every running answer if it moved. Called at
/// send, and when the setting changes (`agent_follows::settings_move`, once the file holds it). The
/// read happens under the channel's own lock, so a send that read the old file can't overwrite a
/// change that landed right after.
pub fn refresh_limit() {
    LIMIT.send_if_modified(|limit| {
        let stored = (from_app().settings.spend_pause)();
        std::mem::replace(limit, stored) != stored
    });
}

/// The limit running answers follow.
pub fn current_limit() -> watch::Receiver<SpendLimit> {
    LIMIT.subscribe()
}

/// How a pause ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PauseOutcome {
    /// The user pressed Keep going.
    KeepGoing,
    /// The user moved the limit above the spend, or to "Never", which answers the question too.
    LimitRaised,
    /// The user pressed Stop (or Ask Cmdr was switched off), or the slot went away.
    Stopped,
}

/// What a turn has spent, as the pause sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TurnSpend {
    /// What the limit is held against: the estimate, or for a model with no price what
    /// `pricing::assumed_cost` counts. ❌ Never shown or stored.
    pub counted_micros: i64,
    pub question: SpendQuestion,
}

/// The question a paused turn asks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SpendQuestion {
    /// The estimated spend so far (micro-USD), or `None` when the model has no price: the turn
    /// checks in on an assumption, and the card says so rather than naming an amount.
    pub cost_micros: Option<i64>,
}

/// One turn's pause point. Empty while the turn runs; holds the question while it waits.
#[derive(Default)]
pub struct PauseSlot {
    waiting: Mutex<Option<Waiting>>,
}

struct Waiting {
    question: SpendQuestion,
    resume: oneshot::Sender<()>,
}

impl PauseSlot {
    /// Wait for the user's answer to `spend`'s question.
    /// The caller emits the event that shows the question; this only waits. `limit` moving above
    /// what's counted answers it as well: the limit itself counts there, ❌ not its next multiple,
    /// or picking a lower limit could resume a turn.
    pub(crate) async fn pause(
        &self,
        spend: TurnSpend,
        mut limit: watch::Receiver<SpendLimit>,
        cancel: &CancellationToken,
    ) -> PauseOutcome {
        let (resume, answered) = oneshot::channel();
        *self.waiting.lock_ignore_poison() = Some(Waiting {
            question: spend.question,
            resume,
        });
        let raised = async {
            let lets_through = |limit: &SpendLimit| limit.is_none_or(|limit| limit > spend.counted_micros);
            if limit.wait_for(lets_through).await.is_err() {
                // Nobody is left to move the limit, so only the user's answer ends the wait.
                std::future::pending::<()>().await;
            }
        };
        let outcome = tokio::select! {
            biased;
            () = cancel.cancelled() => PauseOutcome::Stopped,
            answer = answered => match answer {
                Ok(()) => PauseOutcome::KeepGoing,
                Err(_) => PauseOutcome::Stopped,
            },
            () = raised => PauseOutcome::LimitRaised,
        };
        self.waiting.lock_ignore_poison().take();
        outcome
    }

    /// Answer the question on screen with Keep going. `false` when nothing was waiting (the turn
    /// already went on, stopped, or never paused), so a stale click resumes nothing.
    pub fn keep_going(&self) -> bool {
        let Some(waiting) = self.waiting.lock_ignore_poison().take() else {
            return false;
        };
        waiting.resume.send(()).is_ok()
    }

    /// The question the turn is waiting on, or `None` while it isn't paused. A reloaded rail reads
    /// it to put the question back on screen.
    pub(crate) fn question(&self) -> Option<SpendQuestion> {
        self.waiting.lock_ignore_poison().as_ref().map(|w| w.question)
    }
}

/// The next spend the turn pauses at, after it reached `spent` under `limit`:
/// the smallest multiple of the limit above what it has spent. So a turn that went on past
/// $2 asks again at $4, and one call that jumped from $1.90 to $4.10 asks once, at $6.
fn next_pause_at(spent: i64, limit: i64) -> i64 {
    if limit <= 0 {
        return i64::MAX;
    }
    (spent / limit).saturating_add(1).saturating_mul(limit)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spend(micros: i64) -> TurnSpend {
        TurnSpend {
            counted_micros: micros,
            question: SpendQuestion {
                cost_micros: Some(micros),
            },
        }
    }

    /// A limit nobody moves, already passed by every spend here.
    fn limit() -> watch::Receiver<SpendLimit> {
        watch::Sender::new(Some(1)).subscribe()
    }

    #[tokio::test]
    async fn keep_going_answers_the_pause_on_screen_and_nothing_else() {
        let slot = Arc::new(PauseSlot::default());
        assert!(!slot.keep_going(), "nothing is waiting yet, so a click resumes nothing");

        let waiter = {
            let slot = slot.clone();
            tokio::spawn(async move { slot.pause(spend(2_100_000), limit(), &CancellationToken::new()).await })
        };
        crate::test_support::wait_until_async(Duration::from_secs(2), "the turn to pause", || {
            slot.question().is_some()
        })
        .await;
        assert_eq!(slot.question(), Some(spend(2_100_000).question));
        assert!(slot.keep_going());
        assert!(!slot.keep_going(), "a double click answers nothing more");
        assert_eq!(waiter.await.expect("join"), PauseOutcome::KeepGoing);
        assert_eq!(slot.question(), None);
    }

    #[tokio::test]
    async fn stop_ends_a_pause() {
        let slot = PauseSlot::default();
        let cancel = CancellationToken::new();
        cancel.cancel();
        assert_eq!(slot.pause(spend(1), limit(), &cancel).await, PauseOutcome::Stopped);
        assert_eq!(slot.question(), None, "a stopped pause leaves no question behind");
    }

    #[test]
    fn each_pause_waits_for_the_next_multiple_of_the_limit() {
        assert_eq!(next_pause_at(0, 2_000_000), 2_000_000);
        assert_eq!(next_pause_at(2_100_000, 2_000_000), 4_000_000);
        assert_eq!(next_pause_at(4_100_000, 2_000_000), 6_000_000);
        assert_eq!(next_pause_at(5, 0), i64::MAX);
    }
}
