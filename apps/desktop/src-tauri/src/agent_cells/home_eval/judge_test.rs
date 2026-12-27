//! The judge: an Opus-class model that reads only the prose of a run, against `rubric.md`. One call covers every repeat
//! of a class and start, so what they share is shown once.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};

use cmdr_agent::home_eval::homes;
use cmdr_agent::home_eval::run::{Record, Start};
use cmdr_agent::llm::AgentLlm;
use serde::{Deserialize, Serialize};

use super::run_test::{Ran, Sitting};
use crate::model_eval::{Attempt, Budget, Take, Takes, in_flight, judge, judged_keys, said_yes};

const RUBRIC: &str = include_str!("rubric.md");

/// The rubric's answers for one run. Every yes is a flaw.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct Verdict {
    take: u32,
    q1: String,
    q2: String,
    q3: String,
    #[serde(default)]
    pub(super) why: String,
}

impl Verdict {
    /// What it was flagged for, in the report's words.
    pub(super) fn flags(&self) -> Vec<&'static str> {
        let answers = [
            (&self.q1, "says something that isn't so"),
            (&self.q2, "asks what the person can't answer"),
            (&self.q3, "leaves something without a reason"),
        ];
        let yes = answers.into_iter().filter(|(answer, _)| said_yes(answer));
        yes.map(|(_, words)| words).collect()
    }
}

impl Take for Verdict {
    fn take(&self) -> u32 {
        self.take
    }
}

pub(super) type Judgment = crate::model_eval::Judgment<Verdict>;

/// What the judge reads about `runs`, repeats of one class and start.
fn message(runs: &[Ran]) -> String {
    let asked = match runs[0].job.start {
        Start::Asked => format!("The person asked: {}", homes::messy_downloads().description.request),
        Start::Woken => "Nobody asked: files arrived in ~/Downloads, and the assistant started on its own.".to_string(),
    };
    let takes = runs.iter().enumerate().map(|(at, ran)| take(at + 1, &ran.record));
    format!("{asked}\n{}", takes.collect::<String>())
}

fn take(number: usize, record: &Record) -> String {
    let plans = record.staged.iter().map(|group| {
        let to = group
            .destination
            .as_deref()
            .map(|to| format!(" to {to}"))
            .unwrap_or_default();
        let ops = group.ops.iter().map(|op| match &op.new_name {
            Some(name) => format!("  - {} as {name}\n", op.path),
            None => format!("  - {}\n", op.path),
        });
        format!("- {}{to}\n{}", group.verb.as_token(), ops.collect::<String>())
    });
    let calls = record
        .calls
        .iter()
        .map(|call| format!("- {} {}\n", call.tool, call.arguments));
    format!(
        "\n--- Take {number} ---\nPlans it prepared:\n{}\nTool calls it made:\n{}\nIts reply:\n{}\n",
        plans.collect::<String>(),
        calls.collect::<String>(),
        record.reply
    )
}

/// Has the judge read every run it hasn't yet, and answers how many calls the budget kept from starting.
pub(super) async fn judge_runs(sitting: &Sitting<'_>, budget: &Budget, llm: &dyn AgentLlm, model: &str) -> usize {
    let judged = judged_keys(&sitting.judgments());
    let mut groups: BTreeMap<String, Vec<Ran>> = BTreeMap::new();
    for ran in sitting.runs() {
        if !ran.failed() && !ran.record.reply.trim().is_empty() && !judged.contains(&ran.key()) {
            groups.entry(ran.job.group_key()).or_default().push(ran);
        }
    }
    let lines = sitting.lines("judgments.jsonl");
    let not_started = AtomicUsize::new(0);
    let (lines, kept) = (&lines, &not_started);
    in_flight(
        groups.into_iter().collect(),
        sitting.width,
        |(judge_key, runs)| async move {
            if !budget.admits() {
                kept.fetch_add(1, Ordering::Relaxed);
                return;
            }
            let asked = Takes {
                rubric: RUBRIC,
                message: &message(&runs),
                judge_key,
                keys: runs.iter().map(Attempt::key).collect(),
            };
            let judgment: Judgment = judge(llm, model, asked).await;
            budget.note(judgment.cost_micros);
            lines.push(&judgment);
        },
    )
    .await;
    not_started.into_inner()
}
