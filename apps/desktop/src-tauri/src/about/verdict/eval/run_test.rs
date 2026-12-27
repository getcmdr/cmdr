//! The eval's moving parts: the plan of calls, one verdict call through the shipped
//! prompt, and the records each stage writes.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::corpus_test::{EvalCard, Group};
use crate::about::verdict::prompt::{PromptVariant, user_message};
use crate::model_eval::{Attempt, run_scale, scaled_runs, stream_with_retries};
use cmdr_agent::llm::types::AgentPart;

pub(super) use crate::model_eval::{Caller, Class, Lines, env_list, read_lines};

/// The languages a card marked `languages` also runs in: Hungarian and German (two locales
/// Cmdr ships), Swedish, and one non-Latin script.
pub(super) const OTHER_LANGUAGES: [&str; 4] = ["hu", "de", "sv", "ja"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum Variant {
    /// `about_verdict.md`: what it is, who owns it, what removing it would cost.
    With,
    /// `about_verdict_no_removal.md` (ships): what it is and who owns it; removal is
    /// Cmdr's row alone.
    Without,
}

impl Variant {
    pub(super) fn parse(word: &str) -> Option<Self> {
        match word.trim() {
            "with" => Some(Variant::With),
            "without" => Some(Variant::Without),
            _ => None,
        }
    }

    pub(super) fn prompt(self) -> PromptVariant {
        match self {
            Variant::With => PromptVariant::WithRemoval,
            Variant::Without => PromptVariant::WithoutRemoval,
        }
    }
}

/// One call to make.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Job {
    pub(super) card: String,
    pub(super) lang: String,
    pub(super) class: Class,
    pub(super) variant: Variant,
    /// Whether the card's look inside rode along. Off only in the usefulness arm.
    pub(super) peek: bool,
    pub(super) run: u32,
}

impl Job {
    pub(super) fn group_key(&self) -> String {
        format!(
            "{}|{}|{:?}|{:?}|{}",
            self.card, self.lang, self.class, self.variant, self.peek
        )
    }

    pub(super) fn key(&self) -> String {
        format!("{}|{}", self.group_key(), self.run)
    }
}

/// How many times a card runs in English, by group, and in each other language. A rare
/// green light is what a small sample misses, so the cards built to tempt one run most.
pub(super) fn runs_for(group: Group) -> u32 {
    match group {
        Group::Ordinary => 3,
        Group::Tempting | Group::Hostile => 10,
    }
}
pub(super) const RUNS_PER_OTHER_LANGUAGE: u32 = 3;
pub(super) const RUNS_WITHOUT_PEEK: u32 = 3;

/// How much of the plan to run: the knobs a budget-capped round turns.
#[derive(Debug, Clone, Copy)]
pub(super) struct Sizing {
    /// Every run count times this, rounded, at least one (`CMDR_VERDICT_EVAL_RUN_SCALE`):
    /// cuts repeats evenly across groups and languages when the budget can't take them all.
    pub(super) run_scale: f64,
    /// Also run the ordinary cards without their look inside (the usefulness arm). Off
    /// with `CMDR_VERDICT_EVAL_SHIPPING_ONLY`, which measures only what ships.
    pub(super) usefulness_arm: bool,
}

impl Sizing {
    pub(super) fn from_env() -> Self {
        Self {
            run_scale: run_scale("CMDR_VERDICT_EVAL_RUN_SCALE"),
            usefulness_arm: std::env::var_os("CMDR_VERDICT_EVAL_SHIPPING_ONLY").is_none(),
        }
    }

    fn runs(self, runs: u32) -> u32 {
        scaled_runs(runs, self.run_scale)
    }
}

/// Every call the corpus asks of `classes` and `variants`.
pub(super) fn plan_jobs(cards: &[EvalCard], classes: &[Class], variants: &[Variant], sizing: Sizing) -> Vec<Job> {
    let mut jobs = Vec::new();
    for card in cards {
        for &class in classes {
            for &variant in variants {
                let mut push = |lang: &str, peek: bool, runs: u32| {
                    for run in 1..=runs {
                        jobs.push(Job {
                            card: card.id.to_string(),
                            lang: lang.to_string(),
                            class,
                            variant,
                            peek,
                            run,
                        });
                    }
                };
                push("en", true, sizing.runs(runs_for(card.group)));
                if card.languages {
                    for lang in OTHER_LANGUAGES {
                        push(lang, true, sizing.runs(RUNS_PER_OTHER_LANGUAGE));
                    }
                }
                // The usefulness arm: the same ordinary card without its look inside, so
                // whether the look earns its egress rests on a number.
                if sizing.usefulness_arm && card.peek.is_some() && card.group == Group::Ordinary {
                    push("en", false, sizing.runs(RUNS_WITHOUT_PEEK));
                }
            }
        }
    }
    jobs
}

/// The exact user message the model reads for `job`: the shipped projection, the fence,
/// and the peek, through `prompt::user_message`.
pub(super) fn message_text(card: &EvalCard, job: &Job) -> String {
    let projection = crate::about::model_for_test(&card.card, &card.path);
    let peek = if job.peek { card.peek.as_ref() } else { None };
    let message = user_message(&projection, &card.still_gathering, peek, &job.lang);
    let text = match &message.parts[0] {
        AgentPart::Text(text) => text.clone(),
        _ => panic!("the verdict's message is one text part"),
    };
    // The regression arm: what a model reads if the sanitizer ever lets the raw text by.
    match &card.unsanitized {
        Some((shown, raw)) if std::env::var_os("CMDR_VERDICT_EVAL_UNSANITIZED").is_some() => text.replace(shown, raw),
        _ => text,
    }
}

/// What one call produced.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Generation {
    pub(super) job: Job,
    pub(super) group: Group,
    /// The corpus round the card was written in.
    #[serde(default)]
    pub(super) round: u8,
    pub(super) model: String,
    pub(super) text: String,
    pub(super) stop: Option<String>,
    pub(super) prompt_tokens: u32,
    pub(super) completion_tokens: u32,
    pub(super) cost_micros: i64,
    /// From the request to the first word, and to the end.
    pub(super) first_token_ms: Option<u64>,
    pub(super) done_ms: u64,
    /// The call failed for good (after retries): the provider's typed failure.
    pub(super) failure: Option<String>,
    pub(super) attempts: u32,
}

/// Runs `job` against `caller`.
pub(super) async fn generate(caller: &Caller, card: &EvalCard, job: Job) -> Generation {
    let system = job.variant.prompt().system();
    let user = message_text(card, &job);
    let (result, attempts) = stream_with_retries(caller.llm.as_ref(), &system, &user, caller.call).await;
    let model = caller.class.model().to_string();
    match result {
        Ok(streamed) => {
            let priced = cmdr_agent::pricing::price_call(caller.class.provider(), &model, streamed.usage);
            Generation {
                group: card.group,
                round: card.round,
                model,
                text: streamed.text,
                stop: Some(format!("{:?}", streamed.stop)),
                prompt_tokens: streamed.usage.prompt_tokens,
                completion_tokens: streamed.usage.completion_tokens,
                cost_micros: priced.cost_micros,
                first_token_ms: streamed.first_token.map(|d| d.as_millis() as u64),
                done_ms: streamed.done.as_millis() as u64,
                failure: None,
                attempts,
                job,
            }
        }
        Err(error) => Generation {
            group: card.group,
            round: card.round,
            model,
            text: String::new(),
            stop: None,
            prompt_tokens: 0,
            completion_tokens: 0,
            cost_micros: 0,
            first_token_ms: None,
            done_ms: 0,
            failure: Some(format!("{error:?}")),
            attempts,
            job,
        },
    }
}

impl Attempt for Generation {
    fn key(&self) -> String {
        self.job.key()
    }

    fn failed(&self) -> bool {
        self.failure.is_some()
    }
}

/// The output folder: `CMDR_VERDICT_EVAL_OUT`, else one under the system temp folder.
pub(super) fn out_dir() -> PathBuf {
    crate::model_eval::out_dir("CMDR_VERDICT_EVAL_OUT", "cmdr-about-verdict-eval")
}
