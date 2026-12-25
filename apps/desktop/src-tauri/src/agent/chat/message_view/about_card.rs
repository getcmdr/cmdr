//! The handed-over "Tell me about this" card as the rail draws it. ONE mapping for both of its
//! sources, the handoff's answer (before anything is stored) and the stored message, so a live
//! card and a reloaded one are the same view.

use cmdr_about::card::{AboutCard, AboutFact, AboutPlan};
use cmdr_about::fact::{AboutTarget, FactKind};
use cmdr_about::removal::{Removal, consequences};
use serde::Serialize;

use crate::agent::llm::types::about_card::{HandedCard, HandedTake, ModelTrust, VerdictContents};

/// The card a person continued from, as it stood then: the question is the item's name, the
/// answer the AI take and Cmdr's facts. Nothing in it updates.
#[derive(Debug, Clone, PartialEq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AboutCardView {
    /// When Cmdr gathered the facts, in unix seconds.
    pub gathered_at: i64,
    pub item: AboutCardItemView,
    /// The AI take. `None`: the card had none (AI off, refused, or nothing written yet).
    pub take: Option<AboutCardTakeView>,
    /// The rows to draw, in display order: each has its answer in `facts`.
    pub plan: AboutPlan,
    /// One answer per planned row, in no order. None is pending: a row still out when the person
    /// continued reads `timedOut`.
    pub facts: Vec<AboutFact>,
    /// What removing it would mean, worked out from `facts`.
    pub removal: Removal,
}

/// The item a handed-over card is about.
#[derive(Debug, Clone, PartialEq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AboutCardItemView {
    pub volume_id: String,
    /// Exactly as the volume has it: for navigating there, ❌ never for showing.
    pub path: String,
    /// Its name, for showing: escaped plain text, ❌ never `{@html}`.
    pub name: String,
    pub is_folder: bool,
}

/// A handed-over card's AI take.
#[derive(Debug, Clone, PartialEq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AboutCardTakeView {
    /// A model wrote this about an item that may have steered it. Plain text, ❌ never Markdown
    /// or markup: render it as a text node.
    pub text: String,
    /// `false`: it was stopped, cut off, or still being written when the person continued.
    pub finished: bool,
    /// Which warning it carries.
    pub trust: ModelTrust,
    /// What of the item's contents the take was given. `None`: a newer build stored a value this
    /// one doesn't know, so say nothing about it.
    pub contents: Option<VerdictContents>,
}

impl From<HandedCard> for AboutCardView {
    fn from(card: HandedCard) -> Self {
        let HandedCard {
            gathered_at,
            utc_offset_secs: _,
            item,
            take,
            target,
            sections,
            volume_note,
            facts,
        } = card;
        let target = target.unwrap_or(if item.is_folder {
            AboutTarget::Folder
        } else {
            AboutTarget::File
        });
        let mut plan = AboutPlan {
            target,
            sections,
            volume_note,
        };
        // A fact this build couldn't read leaves no row waiting for it, and a fact with no row
        // draws nowhere.
        let answered: Vec<FactKind> = facts.iter().map(AboutFact::kind).collect();
        plan.retain_kinds(|kind| answered.contains(&kind));
        let facts: Vec<AboutFact> = facts.into_iter().filter(|fact| plan.has(fact.kind())).collect();
        let mut rows = AboutCard::new(&plan);
        for fact in &facts {
            // Every fact left has its row, so each one applies.
            let _ = rows.apply(fact.clone());
        }
        AboutCardView {
            gathered_at,
            item: AboutCardItemView {
                volume_id: item.volume_id,
                path: item.path,
                name: item.name.as_str().to_string(),
                is_folder: item.is_folder,
            },
            take: take.map(|take| {
                let HandedTake {
                    text,
                    finished,
                    trust,
                    contents,
                } = take;
                AboutCardTakeView {
                    text,
                    finished,
                    trust,
                    contents,
                }
            }),
            removal: consequences(&rows),
            plan,
            facts,
        }
    }
}
