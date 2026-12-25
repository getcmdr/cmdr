//! Where a compress's "Cmdr couldn't open this archive afterwards" question stands.
//!
//! A leaf the operation state owns, like `locked_sources_slot.rs`: the state holds the slot and
//! a cancel abandons it, while the compress that arms it and the answer that resumes it live in
//! `unopenable_archive.rs`, a layer above the state. The person deciding is on the `human_wait`
//! clock for as long as it's armed.

use std::sync::{Arc, Mutex};

use tokio::sync::oneshot;

use super::human_wait::{HumanWaitClock, HumanWaitSource};
use super::types::{UnopenableArchiveAnswer, WriteUnopenableArchiveEvent};
use cmdr_fs::ignore_poison::IgnorePoison;

/// The question, once asked, with the sender the parked compress listens on.
pub(crate) struct UnopenableArchiveSlot {
    asking: Mutex<Option<Asking>>,
    human_wait: Arc<HumanWaitClock>,
}

struct Asking {
    answer: oneshot::Sender<UnopenableArchiveAnswer>,
    question: WriteUnopenableArchiveEvent,
}

impl UnopenableArchiveSlot {
    pub(super) fn new(human_wait: Arc<HumanWaitClock>) -> Self {
        Self {
            asking: Mutex::new(None),
            human_wait,
        }
    }

    /// Arms the slot with `question` and hands back what the compress waits on. Arm BEFORE
    /// emitting: an answer can only follow a question someone saw.
    pub(super) fn arm(&self, question: WriteUnopenableArchiveEvent) -> oneshot::Receiver<UnopenableArchiveAnswer> {
        let (answer, receiver) = oneshot::channel();
        let mut asking = self.asking.lock_ignore_poison();
        *asking = Some(Asking { answer, question });
        self.human_wait.set(HumanWaitSource::UnopenableArchive, true);
        receiver
    }

    /// The question this compress is parked on, for a reader that wasn't listening when it went
    /// out. `None` once answered or abandoned.
    pub(crate) fn pending(&self) -> Option<WriteUnopenableArchiveEvent> {
        self.asking
            .lock_ignore_poison()
            .as_ref()
            .map(|asking| asking.question.clone())
    }

    /// Whether the question stands unanswered.
    pub(crate) fn is_awaiting(&self) -> bool {
        self.asking.lock_ignore_poison().is_some()
    }

    /// Drops the pending question, so the parked compress reads its receiver's `Err` as a
    /// cancel. What a cancel does.
    pub(crate) fn abandon(&self) {
        let mut asking = self.asking.lock_ignore_poison();
        asking.take();
        self.human_wait.set(HumanWaitSource::UnopenableArchive, false);
    }

    /// Delivers the answer. `false` when nothing was asked, the compress stopped listening, or
    /// the answer is a zip the question didn't offer, which leaves the question standing.
    pub(crate) fn answer(&self, answer: UnopenableArchiveAnswer) -> bool {
        let mut asking = self.asking.lock_ignore_poison();
        let offered = |asking: &mut Asking| answer != UnopenableArchiveAnswer::MakeZip || asking.question.can_make_zip;
        let Some(pending) = asking.take_if(offered) else {
            return false;
        };
        self.human_wait.set(HumanWaitSource::UnopenableArchive, false);
        pending.answer.send(answer).is_ok()
    }
}
