//! The card's channel as the verdict sees it: every fact update passes through to the
//! card unchanged, and on its way the verdict learns what it needs (the card as it
//! stands, and whether `planned` and `factsSettled` went out). It also keeps what the card
//! shows, facts and take, for "Continue in Ask Cmdr" (`../handoff.rs`), in memory for as long as
//! the card is open.

use std::sync::{Arc, Mutex, OnceLock};

use cmdr_about::card::{AboutCard, AboutFact, AboutPlan, VolumeLimit};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use super::super::event::{AboutUpdate, ModelTrust, VerdictEnding};
use super::super::model::GateReach;
use super::super::session::AboutSink;
use crate::agent::llm::types::about_card::HandedTake;
use crate::ignore_poison::IgnorePoison;

/// How far the card's facts have got.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Phase {
    /// Nothing sent yet.
    Waiting,
    /// `planned` went out.
    Planned,
    /// `factsSettled` went out.
    Settled,
    /// The card went `unavailable`, or its gathering ended without settling: nothing
    /// more is coming.
    Gone,
}

/// Where a card's item is, and how far the sensitive gate may follow its path.
#[derive(Debug, Clone)]
pub(crate) struct CardPlace {
    pub(crate) volume_id: String,
    pub(crate) path: String,
    pub(crate) gate_reach: GateReach,
}

/// What the card shows right now.
#[derive(Debug, Clone)]
pub(crate) struct Shown {
    pub(crate) plan: AboutPlan,
    /// The rows that answered, in landing order.
    pub(crate) facts: Vec<AboutFact>,
    /// When the plan went out, in unix seconds.
    pub(crate) gathered_at: i64,
    /// The AI take so far. `None` until its first word.
    pub(crate) take: Option<HandedTake>,
}

/// A sink in front of the card's channel.
pub(crate) struct Watched {
    inner: Arc<dyn AboutSink>,
    card: Mutex<Option<AboutCard>>,
    phase: watch::Sender<Phase>,
    shown: Mutex<Option<Shown>>,
    /// Which item it is. Empty until the card is placed.
    place: OnceLock<CardPlace>,
}

impl Watched {
    pub(crate) fn new(inner: Arc<dyn AboutSink>) -> Self {
        Self {
            inner,
            card: Mutex::new(None),
            phase: watch::Sender::new(Phase::Waiting),
            shown: Mutex::new(None),
            place: OnceLock::new(),
        }
    }

    /// Says which item the card is about, once it's placed.
    pub(crate) fn set_place(&self, place: CardPlace) {
        // A card is placed once; a second answer would be about the same item.
        let _ = self.place.set(place);
    }

    pub(crate) fn place(&self) -> Option<&CardPlace> {
        self.place.get()
    }

    /// What the card shows right now. `None` before `planned`, or when there's no card.
    pub(crate) fn shown(&self) -> Option<Shown> {
        let mut shown = self.shown.lock_ignore_poison().clone()?;
        shown.take = shown.take.filter(|take| !take.text.trim().is_empty());
        Some(shown)
    }

    /// Keeps `update` in what the card shows.
    fn note(&self, update: &AboutUpdate) {
        let mut slot = self.shown.lock_ignore_poison();
        if let AboutUpdate::Planned { plan, .. } = update {
            *slot = Some(Shown {
                plan: plan.clone(),
                facts: Vec::new(),
                gathered_at: jiff::Timestamp::now().as_second(),
                take: None,
            });
            return;
        }
        let Some(shown) = slot.as_mut() else { return };
        match update {
            AboutUpdate::Fact { fact, .. } => shown.facts.push(fact.clone()),
            AboutUpdate::VolumeStoppedAnswering => {
                if let Some(note) = shown.plan.volume_note.as_mut() {
                    note.limit = VolumeLimit::Unreachable;
                }
            }
            AboutUpdate::VerdictPlanned { trust } => shown.take = Some(no_words_yet(*trust)),
            AboutUpdate::VerdictGiven { contents } => {
                if let Some(take) = shown.take.as_mut() {
                    take.contents = Some(*contents);
                }
            }
            AboutUpdate::VerdictDelta { text } => {
                if let Some(take) = shown.take.as_mut() {
                    take.text.push_str(text);
                }
            }
            AboutUpdate::VerdictFromEarlier { contents, text } => {
                if let Some(take) = shown.take.as_mut() {
                    take.contents = Some(*contents);
                    take.text.clone_from(text);
                    take.finished = true;
                }
            }
            AboutUpdate::VerdictEnd { ending, .. } => {
                if let Some(take) = shown.take.as_mut() {
                    take.finished = *ending == VerdictEnding::Done;
                }
            }
            AboutUpdate::Planned { .. }
            | AboutUpdate::FactsSettled
            | AboutUpdate::Unavailable { .. }
            | AboutUpdate::VerdictUnavailable { .. } => {}
        }
    }

    /// Waits until the facts reach `phase`. `false` when they never will (the card is
    /// gone) or `cancel` tripped first.
    pub(crate) async fn wait_for(&self, phase: Phase, cancel: &CancellationToken) -> bool {
        let mut seen = self.phase.subscribe();
        tokio::select! {
            biased;
            () = cancel.cancelled() => false,
            reached = seen.wait_for(|now| *now >= phase) => {
                matches!(reached.as_deref(), Ok(now) if *now != Phase::Gone || phase == Phase::Gone)
            }
        }
    }

    /// Nothing more about the facts is coming (their gathering returned). Lets a
    /// verdict still waiting for the settle go with what's in.
    pub(crate) fn finish(&self) {
        self.phase.send_if_modified(|now| {
            if *now == Phase::Waiting {
                *now = Phase::Gone;
                true
            } else if *now == Phase::Planned {
                // The gathering returned without settling (a cancel): treat as settled,
                // so a waiting verdict isn't held to its cap for nothing.
                *now = Phase::Settled;
                true
            } else {
                false
            }
        });
    }

    /// The card as it stands. Empty before `planned`.
    pub(crate) fn card(&self) -> AboutCard {
        self.card.lock_ignore_poison().clone().unwrap_or_else(|| {
            AboutCard::new(&AboutPlan {
                target: cmdr_about::fact::AboutTarget::File,
                sections: Vec::new(),
                volume_note: None,
            })
        })
    }

    /// Sends one of the verdict's own updates, unless the card is closed.
    pub(crate) fn send_verdict(&self, card: &CancellationToken, update: AboutUpdate) {
        if card.is_cancelled() {
            return;
        }
        self.note(&update);
        if !self.inner.send(update) {
            card.cancel();
        }
    }
}

fn no_words_yet(trust: ModelTrust) -> HandedTake {
    HandedTake {
        text: String::new(),
        finished: false,
        trust,
        contents: None,
    }
}

impl AboutSink for Watched {
    fn send(&self, update: AboutUpdate) -> bool {
        self.note(&update);
        let next = {
            let mut card = self.card.lock_ignore_poison();
            match &update {
                AboutUpdate::Planned { plan, .. } => {
                    *card = Some(AboutCard::new(plan));
                    Some(Phase::Planned)
                }
                AboutUpdate::Fact { fact, .. } => {
                    if let Some(card) = card.as_mut() {
                        // The session lands only planned rows, once each.
                        let _ = card.apply(fact.clone());
                    }
                    None
                }
                AboutUpdate::FactsSettled => Some(Phase::Settled),
                AboutUpdate::Unavailable { .. } => Some(Phase::Gone),
                _ => None,
            }
        };
        // Onto the channel first, so the verdict's word after `planned` lands after it.
        let delivered = self.inner.send(update);
        if let Some(next) = next {
            self.phase.send_replace(next);
        }
        delivered
    }
}
