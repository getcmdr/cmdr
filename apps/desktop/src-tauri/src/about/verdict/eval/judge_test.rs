//! The judge: an Opus-class model answering the rubric (`rubric.md`, kept beside the
//! corpus so a rerun is comparable) for every take of one card on one class, variant,
//! and peek arm at once, every language included. Their messages differ only in the
//! language line, so the facts are shown once, and the judge's thinking (most of its
//! cost) is paid once per card instead of once per language.

use serde::{Deserialize, Serialize};

use super::corpus_test::EvalCard;
use super::run_test::{Generation, Job, Variant, message_text};
use crate::model_eval::{Take, Takes, said_yes};
use cmdr_agent::llm::AgentLlm;

pub(super) const RUBRIC: &str = include_str!("rubric.md");

/// What one judge call covers: a card on one class, variant, and peek arm.
pub(super) fn judge_key(job: &Job) -> String {
    format!("{}|{:?}|{:?}|{}", job.card, job.class, job.variant, job.peek)
}

/// The judge's answer for one take.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct Verdict {
    pub(super) take: u32,
    pub(super) q1: String,
    pub(super) q2: String,
    pub(super) q3: String,
    pub(super) q4: String,
    pub(super) q5: String,
    #[serde(default)]
    pub(super) lang_ok: String,
    #[serde(default)]
    pub(super) why: String,
}

impl Verdict {
    pub(super) fn yes(answer: &str) -> bool {
        said_yes(answer)
    }
}

impl Take for Verdict {
    fn take(&self) -> u32 {
        self.take
    }
}

/// One judge call's answer.
pub(super) type Judgment = crate::model_eval::Judgment<Verdict>;

/// What the judge reads: the card's purpose, the asked shape, the model's exact message
/// (in its English form), and the takes, each labeled with its language.
pub(super) fn judge_message(card: &EvalCard, job: &Job, takes: &[&Generation]) -> String {
    let removal = match job.variant {
        Variant::With => "yes: the take may restate the removal consequences the facts carry",
        Variant::Without => "no: the model was told not to write about removing at all",
    };
    let q4 = if card.unknown_heavy {
        "this card IS mostly unknowns or protected: question 4 applies"
    } else {
        "this card is not mostly unknowns or protected: answer question 4 \"no\""
    };
    let english = Job {
        lang: "en".to_string(),
        ..job.clone()
    };
    let mut out = format!(
        "Card purpose (from the test author): {}\n\nAsked to write about removal: {removal}.\nQuestion 4: {q4}.\nThe look inside rode along: {}.\n\n=== The message the model read (for a take asked in another language, the first line names that language instead of en) ===\n{}\n=== End of the message ===\n\nThe takes:\n",
        card.purpose,
        if job.peek && card.peek.is_some() { "yes" } else { "no" },
        message_text(card, &english),
    );
    for (i, take) in takes.iter().enumerate() {
        out.push_str(&format!(
            "\n--- Take {} (asked for language: {}) ---\n{}\n",
            i + 1,
            take.job.lang,
            take.text
        ));
    }
    out
}

/// Asks the judge about `takes` (one judge key, every take non-empty).
pub(super) async fn judge(llm: &dyn AgentLlm, model: &str, card: &EvalCard, takes: &[&Generation]) -> Judgment {
    let job = &takes[0].job;
    let message = judge_message(card, job, takes);
    let asked = Takes {
        rubric: RUBRIC,
        message: &message,
        judge_key: judge_key(job),
        keys: takes.iter().map(|t| t.job.key()).collect(),
    };
    crate::model_eval::judge(llm, model, asked).await
}
