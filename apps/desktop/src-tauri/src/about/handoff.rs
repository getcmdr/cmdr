//! "Continue in Ask Cmdr": the open card, snapshotted for the chat (#2471).
//!
//! The backend owns the content. The frontend asks for a handoff by the card's request id and
//! gets an opaque id plus the view to draw; the send hands that id back. ❌ No IPC argument
//! carries a fact or the take's text toward a prompt.
//!
//! The order: snapshot ([`OpenCards`], before the card's cancel) → [`Stash`], in memory only →
//! [`Stash::claim`] at send → the sensitive gate and the projection ([`Claimed::part`]) → the
//! thread → [`Claimed::spend`]. A claim dropped before its spend goes back, so a refused send
//! keeps the card. Nothing here calls a model. Docs: `DETAILS.md` § Continue in Ask Cmdr.

use std::collections::VecDeque;
use std::sync::{Arc, LazyLock, Mutex};

use cmdr_about::card::{AboutCard, AboutFact};
use cmdr_about::fact::{AboutTarget, Fact, UnknownWhy};
use cmdr_about::model::ModelCard;
use cmdr_about::text::ItemText;
use serde::Serialize;
use serde_json::{Value, json};

use super::model::{GateReach, for_agent, gate_within, leave_visits_out};
use super::session::PROBE_BUDGET;
use super::verdict::{CardPlace, Watched};
use crate::agent::chat::message_view::about_card::AboutCardView;
use crate::agent::llm::types::about_card::{AboutCardPart, HandedCard, HandedItem, HandedTake, VerdictContents};
use crate::ignore_poison::IgnorePoison;

/// The most open cards remembered. The frontend shows one at a time; the rest are closes that
/// never came (a webview reload).
const MAX_OPEN: usize = 8;

/// The most handoffs waiting for a send. The rail holds one; the rest were abandoned.
const MAX_STASHED: usize = 4;

/// The longest take that rides along, in characters. A take is two or three sentences under a
/// token cap, but a custom endpoint can ignore the cap.
const MAX_TAKE_CHARS: usize = 4_000;

/// The most bytes of projection JSON a card may spend of the prompt: about 4,000 tokens, an
/// eighth of the smallest window Ask Cmdr runs on. An ordinary card takes one to six KB.
const MAX_PROJECTION_BYTES: usize = 16_000;

/// The cards on screen, by request id, for as long as they're open. Apart from `registry.rs`,
/// which forgets a settled card after a minute: a person can read one for ten.
#[derive(Default)]
pub(crate) struct OpenCards(Mutex<VecDeque<(String, Arc<Watched>)>>);

impl OpenCards {
    pub(crate) fn open(&self, request_id: &str, card: Arc<Watched>) {
        let mut open = self.0.lock_ignore_poison();
        open.retain(|(id, _)| id != request_id);
        if open.len() >= MAX_OPEN {
            open.pop_front();
        }
        open.push_back((request_id.to_string(), card));
    }

    pub(crate) fn close(&self, request_id: &str) {
        self.0.lock_ignore_poison().retain(|(id, _)| id != request_id);
    }

    fn get(&self, request_id: &str) -> Option<Arc<Watched>> {
        let open = self.0.lock_ignore_poison();
        open.iter()
            .find(|(id, _)| id == request_id)
            .map(|(_, card)| Arc::clone(card))
    }
}

/// A card waiting to be sent: what the rail draws, and the rows its projection is built from.
#[derive(Debug, Clone)]
struct HandOff {
    card: HandedCard,
    rows: AboutCard,
    gate_reach: GateReach,
}

/// The handoffs waiting for their send. In memory only: nothing of an abandoned one is stored.
#[derive(Default)]
pub(crate) struct Stash(Mutex<VecDeque<(String, HandOff)>>);

/// What `about_hand_off` answers.
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AboutHandOff {
    /// Goes back with the thread's first message (`ask_cmdr_send_message`). Opaque.
    pub handoff_id: String,
    /// The card to draw until then, the same view the stored message answers after.
    pub card: AboutCardView,
}

/// Snapshots `request_id`'s card into `stash`. `None` when that card isn't open or has no plan
/// yet (or can't be gathered), so there's nothing to continue from.
pub(crate) fn hand_off(open: &OpenCards, stash: &Stash, request_id: &str) -> Option<AboutHandOff> {
    let handoff = snapshot(open.get(request_id)?.as_ref())?;
    let card = AboutCardView::from(handoff.card.clone());
    let handoff_id = uuid::Uuid::new_v4().to_string();
    stash.put(handoff_id.clone(), handoff);
    Some(AboutHandOff { handoff_id, card })
}

fn snapshot(watched: &Watched) -> Option<HandOff> {
    let CardPlace {
        volume_id,
        path,
        gate_reach,
    } = watched.place()?.clone();
    let shown = watched.shown()?;
    let mut facts = shown.facts;
    for fact in &mut facts {
        if let AboutFact::Importance(Fact::Known(importance)) = fact {
            leave_visits_out(importance);
        }
    }
    let mut rows = AboutCard::new(&shown.plan);
    for fact in &facts {
        // The session lands only planned rows, so each one applies.
        let _ = rows.apply(fact.clone());
    }
    // The card closes now, so a row still out never lands: say so, ❌ never "pending" for good.
    facts.extend(rows.settle_pending(UnknownWhy::TimedOut));

    let name = match &rows.identity {
        Some(Fact::Known(identity)) => identity.name.clone(),
        _ => ItemText::new(last_component(&path)),
    };
    let is_folder = matches!(
        shown.plan.target,
        AboutTarget::Folder | AboutTarget::AppBundle | AboutTarget::Package
    );
    Some(HandOff {
        card: HandedCard {
            gathered_at: shown.gathered_at,
            utc_offset_secs: crate::agent::chat::session::local_offset().seconds(),
            item: HandedItem {
                volume_id,
                path,
                name,
                is_folder,
            },
            take: shown.take.map(cut),
            target: Some(shown.plan.target),
            sections: shown.plan.sections,
            volume_note: shown.plan.volume_note,
            facts,
        },
        rows,
        gate_reach,
    })
}

/// The last component of a volume's path (always `/`-separated), for an item whose identity
/// Cmdr couldn't read.
fn last_component(path: &str) -> &str {
    let trimmed = path.trim_end_matches('/');
    let name = trimmed.rsplit('/').next().unwrap_or(trimmed);
    if name.is_empty() { path } else { name }
}

/// `take`, no longer than [`MAX_TAKE_CHARS`]. One that had to be cut isn't finished.
fn cut(mut take: HandedTake) -> HandedTake {
    if let Some((at, _)) = take.text.char_indices().nth(MAX_TAKE_CHARS) {
        take.text.truncate(at);
        take.text.push('…');
        take.finished = false;
    }
    take
}

impl Stash {
    fn put(&self, id: String, handoff: HandOff) {
        let mut stashed = self.0.lock_ignore_poison();
        if stashed.len() >= MAX_STASHED {
            stashed.pop_front();
        }
        stashed.push_back((id, handoff));
    }

    /// Takes the handoff out for one send, so a second send with the same id finds nothing. It
    /// goes back unless the send spends it. `None`: no such handoff (spent, or pushed out).
    pub(crate) fn claim(&self, id: &str) -> Option<Claimed<'_>> {
        let mut stashed = self.0.lock_ignore_poison();
        let at = stashed.iter().position(|(stashed_id, _)| stashed_id == id)?;
        let (id, handoff) = stashed.remove(at)?;
        Some(Claimed {
            stash: self,
            held: Some((id, handoff)),
        })
    }
}

/// A handoff one send holds. Dropping it puts the card back.
pub(crate) struct Claimed<'a> {
    stash: &'a Stash,
    held: Option<(String, HandOff)>,
}

impl Claimed<'_> {
    /// The message part this card becomes. The send is the moment its facts leave, so the
    /// sensitive gate runs here, right before the projection: a protected item sends name-level
    /// facts, as `about_item` does, and its take stays out of the prompt: it was written from the
    /// facts and contents the gate now holds back. Only a take the gate already limited to
    /// name-level facts still goes.
    pub(crate) async fn part(&self) -> Option<AboutCardPart> {
        let (_, handoff) = self.held.as_ref()?;
        let path = &handoff.card.item.path;
        let gated = gate_within(path, handoff.gate_reach, PROBE_BUDGET).await;
        if let Some(refusal) = gated.refusal() {
            crate::tools::sensitive::note_refusal(crate::security_log::ContentTool::AboutItem, refusal);
        }
        let take_left_out = gated.protected().is_some()
            && matches!(&handoff.card.take, Some(take) if take.contents != Some(VerdictContents::Protected));
        Some(AboutCardPart {
            take_left_out,
            facts_for_model: projection_text(&for_agent(&handoff.rows, path, gated)),
            card: handoff.card.clone(),
        })
    }

    /// The thread has the card now: it's never sent twice.
    pub(crate) fn spend(mut self) {
        self.held = None;
    }
}

impl Drop for Claimed<'_> {
    fn drop(&mut self) {
        if let Some((id, handoff)) = self.held.take() {
            self.stash.put(id, handoff);
        }
    }
}

/// The projection as JSON, under [`MAX_PROJECTION_BYTES`]. Past it, whole rows go, biggest
/// first, and `rowsLeftOut` names them: ❌ never a row cut in half, which would read as a fact.
/// What the item is and where stays.
fn projection_text(card: &ModelCard) -> String {
    bounded(
        serde_json::to_value(card).unwrap_or_else(|_| json!({})),
        MAX_PROJECTION_BYTES,
    )
}

fn bounded(mut facts: Value, most: usize) -> String {
    const ALWAYS: [&str; 5] = ["target", "path", "contentsStayHome", "identity", LEFT_OUT];
    const LEFT_OUT: &str = "rowsLeftOut";
    loop {
        let text = facts.to_string();
        let Some(rows) = facts.as_object_mut().filter(|_| text.len() > most) else {
            return text;
        };
        let biggest = rows
            .iter()
            .filter(|(row, _)| !ALWAYS.contains(&row.as_str()))
            .max_by_key(|(_, fact)| fact.to_string().len())
            .map(|(row, _)| row.clone());
        let Some(row) = biggest else {
            return text;
        };
        rows.remove(&row);
        match rows.get_mut(LEFT_OUT).and_then(Value::as_array_mut) {
            Some(left_out) => left_out.push(json!(row)),
            None => {
                rows.insert(LEFT_OUT.to_string(), json!([row]));
            }
        }
    }
}

/// The app's open cards.
pub(crate) static OPEN: LazyLock<OpenCards> = LazyLock::new(OpenCards::default);

/// The app's waiting handoffs.
pub(crate) static STASH: LazyLock<Stash> = LazyLock::new(Stash::default);

#[cfg(test)]
#[path = "handoff_tests.rs"]
pub(crate) mod tests;
