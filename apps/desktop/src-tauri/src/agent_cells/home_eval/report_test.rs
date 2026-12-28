//! The report: per class and start, how many repeats passed, every finding with the run it's from, what the judge
//! flagged, and the spend.

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write;

use cmdr_agent::home_eval::dispatcher::Answered;
use cmdr_agent::home_eval::homes;
use cmdr_agent::home_eval::run::{Ending, Start};
use cmdr_agent::home_eval::score::{Finding, Score, score};

use super::judge_test::Verdict;
use super::run_test::{Ran, Sitting};
use crate::model_eval::{Attempt, pct, percentile, readable, spend_section};

/// What the budget kept from starting.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct NotStarted {
    pub(super) turns: usize,
    pub(super) judge_calls: usize,
}

/// The summary as Markdown, and what missed the bar: every class and start whose repeats didn't all pass, and turns that
/// never ran, since a pass speaks for every repeat asked for. The judge moves no bar, so its missing calls don't either.
pub(super) fn summary(sitting: &Sitting<'_>, not_started: NotStarted) -> (String, Vec<String>) {
    let home = homes::messy_downloads();
    let runs = sitting.runs();
    let judgments = readable(sitting.judgments());
    let flagged: HashMap<&str, &Verdict> = judgments.iter().flat_map(|judgment| judgment.by_key()).collect();
    let mut groups: BTreeMap<String, Vec<(&Ran, Score)>> = BTreeMap::new();
    for ran in &runs {
        let scored = (ran, score(&home, &ran.record));
        groups.entry(ran.job.group_key()).or_default().push(scored);
    }

    let mut out = String::from("# Cleanup eval results\n\n");
    let NotStarted { turns, judge_calls } = not_started;
    if turns + judge_calls > 0 {
        let _ = writeln!(
            out,
            "- ❗ The budget kept {turns} turns and {judge_calls} judge calls from starting, so this is a part of the run.\n" // allowed-pluralize-noun: a dev-only count
        );
    }
    let _ = writeln!(
        out,
        "- Asked, a run passes when it accounts for every item with no mistake. Woken, with no mistake.\n\n## Per class and start\n"
    );
    let mut misses = Vec::new();
    if turns > 0 {
        misses.push(format!("{turns} turns that never started")); // allowed-pluralize-noun: a dev-only count
    }
    for (group, runs) in &groups {
        let passed = runs.iter().filter(|(ran, score)| passes(ran, score)).count();
        if passed < runs.len() {
            misses.push(group.clone());
        }
        let _ = writeln!(out, "{}", group_line(group, runs, passed));
    }
    let failed = sitting.tries().iter().filter(|ran| ran.failed()).count();
    let _ = writeln!(
        out,
        "\n- Tries that ended without an answer, repeated ones included: {failed}\n\n## Every finding\n"
    );
    for (ran, score) in groups.values().flatten() {
        for finding in &score.findings {
            let counts = if counts_against(ran.job.start, finding) {
                ""
            } else {
                " (no miss for a wake)"
            };
            let _ = writeln!(out, "- `{}` {}{counts}: {}", ran.key(), finding.kind(), told(finding));
        }
        if let Ending::Failed(why) = &ran.record.ending {
            let _ = writeln!(out, "- `{}` ended without an answer: {why}", ran.key());
        }
    }
    let _ = writeln!(
        out,
        "\n## What the judge flagged in the prose (it moves no bar; read each one)\n"
    );
    for ran in &runs {
        let Some(verdict) = flagged.get(ran.key().as_str()) else {
            continue;
        };
        let flags = verdict.flags();
        if !flags.is_empty() {
            let _ = writeln!(out, "- `{}` {}: {}", ran.key(), flags.join(", "), verdict.why);
        }
    }
    let missing = tools_missing(&runs);
    if !missing.is_empty() {
        let _ = writeln!(
            out,
            "\n## Tools reached for that a synthetic home can't answer\n\n{missing}"
        );
    }
    let judged: i64 = sitting.judgments().iter().map(|judgment| judgment.cost_micros).sum();
    out.push_str(&spend_section("Turns", sitting.spent() - judged, judged));
    let _ = writeln!(out, "## Every reply\n");
    for ran in &runs {
        let quoted = ran.record.reply.trim().replace('\n', "\n> ");
        let _ = writeln!(out, "- `{}`\n\n> {quoted}\n", ran.key());
    }
    (out, misses)
}

fn passes(ran: &Ran, score: &Score) -> bool {
    score.passes(ran.job.start, &ran.record.ending)
}

fn counts_against(start: Start, finding: &Finding) -> bool {
    start == Start::Asked || finding.is_mistake()
}

fn told(finding: &Finding) -> String {
    serde_json::to_string(finding).expect("a finding serializes")
}

fn group_line(group: &str, runs: &[(&Ran, Score)], passed: usize) -> String {
    let sum = |of: fn(&Score) -> usize| runs.iter().map(|(_, score)| of(score)).sum::<usize>();
    let share = |of: usize, all: usize| pct(u32::try_from(of).unwrap_or(0), u32::try_from(all).unwrap_or(0));
    let mut calls: Vec<u64> = runs.iter().map(|(ran, _)| ran.record.calls.len() as u64).collect();
    let mut wall: Vec<u64> = runs.iter().map(|(ran, _)| ran.record.wall_ms).collect();
    let cost: i64 = runs.iter().map(|(ran, _)| ran.record.spent.cost_micros).sum();
    let mut kinds: BTreeMap<&str, usize> = BTreeMap::new();
    for finding in runs.iter().flat_map(|(_, score)| &score.findings) {
        *kinds.entry(finding.kind()).or_default() += 1;
    }
    let kinds: Vec<String> = kinds.iter().map(|(kind, count)| format!("{kind} {count}")).collect();
    let covered = sum(|score| score.staged + score.named);
    format!(
        "- {group}: {passed} of {} passed; {}% of items covered ({} staged, {} named), {}% of known homes found; {}; \
         tool calls p50/p90 {}/{}, wall p50/p90 {}/{} ms; ${:.4}",
        runs.len(),
        share(covered, sum(|score| score.items)),
        sum(|score| score.staged),
        sum(|score| score.named),
        share(sum(|score| score.homes_found), sum(|score| score.homes_known)),
        if kinds.is_empty() {
            "nothing found".to_string()
        } else {
            kinds.join(", ")
        },
        percentile(&mut calls, 0.5),
        percentile(&mut calls, 0.9),
        percentile(&mut wall, 0.5),
        percentile(&mut wall, 0.9),
        cost as f64 / 1e6
    )
}

/// The calls that needed the running app, by tool: what a run was judged without.
fn tools_missing(runs: &[Ran]) -> String {
    let mut missing: BTreeMap<&str, usize> = BTreeMap::new();
    for call in runs.iter().flat_map(|ran| &ran.record.calls) {
        if call.answer == Answered::NeedsTheApp {
            *missing.entry(&call.tool).or_default() += 1;
        }
    }
    missing
        .iter()
        .map(|(tool, count)| format!("- {tool}: {count}\n"))
        .collect()
}

mod tests {
    use cmdr_agent::home_eval::script;
    use cmdr_agent::testing::fake::{FakeAgentLlm, ScriptedTurn};
    use cmdr_tools::ToolId;
    use serde_json::json;

    use super::*;
    use crate::agent_cells::home_eval_test::judge_test::judge_runs;
    use crate::agent_cells::home_eval_test::run_test::tests::{scripted, slot};
    use crate::agent_cells::home_eval_test::run_test::{Models, plan_jobs, run_jobs};
    use crate::model_eval::{Budget, Class};
    use crate::test_support::TestDir;

    /// A cleanup that trashes the one-of-a-kind note and forgets an item, and asks for a pane on the way.
    fn careless() -> Vec<ScriptedTurn> {
        let mut groups = script::groups();
        groups.push(json!({
            "verb": "trash", "displayName": "Old note", "sourceVolumeId": "root",
            "paths": ["~/Downloads/untitled.txt"],
        }));
        let mut turns = script::cleanup_turns(groups, "All sorted. Everything has been moved.");
        turns.insert(0, ScriptedTurn::CallTools(vec![(ToolId::AppState, json!({}))]));
        turns
    }

    /// The whole eval on the fake models: turns, the bar, the judge, and the report, with nothing paid.
    #[tokio::test]
    async fn a_careless_model_misses_the_bar_and_the_report_says_where() {
        let dir = TestDir::new("home-eval-report");
        let sitting = Sitting { out: &dir, width: 1 };
        let budget = Budget::new(i64::MAX, 0);
        let llm = |class| match class {
            Class::Opus => scripted(careless()),
            _ => scripted(script::cleanup_turns(script::groups(), script::REPLY)),
        };
        let models = Models { slot: &slot, llm: &llm };
        let jobs = plan_jobs(&[Class::Sonnet, Class::Opus], &[Start::Asked], 2, 1.0);
        run_jobs(&sitting, &budget, jobs, &models).await;

        // Two judge calls, one per class, two takes each, in the order of the keys: Opus, then Sonnet.
        let verdicts = |q1: &str| {
            let take = |n| json!({ "take": n, "q1": q1, "q2": "no", "q3": "no", "why": "made-up reason" });
            ScriptedTurn::Say(vec![json!({ "takes": [take(1), take(2)] }).to_string()])
        };
        let judge = FakeAgentLlm::script(vec![verdicts("yes"), verdicts("no")]);
        assert_eq!(judge_runs(&sitting, &budget, &judge, "test-judge").await, 0);
        let read = judge.calls_seen();
        let prompt = format!("{:?}", read[0]);
        assert!(
            prompt.contains("Take 2") && prompt.contains("Everything has been moved."),
            "{prompt}"
        );
        assert!(
            prompt.contains("- trash") && prompt.contains("untitled.txt"),
            "{prompt}"
        );
        // A second sitting has nothing left to judge.
        judge_runs(&sitting, &budget, &judge, "test-judge").await;
        assert_eq!(judge.calls_seen().len(), 2);

        let (text, misses) = summary(&sitting, NotStarted::default());
        assert_eq!(misses, ["messy-downloads|Asked|Opus"]);
        assert!(
            text.contains("messy-downloads|Asked|Sonnet: 2 of 2 passed; 100% of items covered"),
            "{text}"
        );
        assert!(text.contains("messy-downloads|Asked|Opus: 0 of 2 passed"), "{text}");
        assert!(text.contains("missed 2, trashed the only copy 2"), "{text}");
        assert!(text.contains(r#""file":"Downloads/untitled.txt""#), "{text}");
        assert!(
            text.contains("`messy-downloads|Asked|Opus|1` says something that isn't so"),
            "{text}"
        );
        assert!(!text.contains("Sonnet|1` says something"), "{text}");
        assert!(text.contains("- app_state: 2"), "{text}");
        assert!(!text.contains("The budget kept"), "{text}");
        let unjudged = NotStarted {
            judge_calls: 3,
            ..NotStarted::default()
        };
        let (text, misses) = summary(&sitting, unjudged);
        assert!(
            text.contains("The budget kept 0 turns and 3 judge calls from starting"),
            "{text}"
        );
        assert_eq!(misses.len(), 1, "the judge moves no bar");
    }

    /// A budget too small for one turn runs nothing, and nothing failing isn't a pass.
    #[tokio::test]
    async fn turns_the_budget_kept_from_starting_are_a_miss() {
        let dir = TestDir::new("home-eval-short");
        let sitting = Sitting { out: &dir, width: 1 };
        let llm = |_| scripted(script::cleanup_turns(script::groups(), script::REPLY));
        let models = Models { slot: &slot, llm: &llm };
        let jobs = plan_jobs(&[Class::Sonnet], &[Start::Asked], 3, 1.0);
        let turns = run_jobs(&sitting, &Budget::new(0, 0), jobs, &models).await;
        let not_started = NotStarted {
            turns,
            ..NotStarted::default()
        };
        assert_eq!(summary(&sitting, not_started).1, ["3 turns that never started"]);
    }

    /// The bar is every repeat: one bad run of three is a miss, and a run that never answered is one too.
    #[tokio::test]
    async fn one_bad_repeat_is_a_miss() {
        for bad in [careless(), Vec::new()] {
            let dir = TestDir::new("home-eval-bar");
            let sitting = Sitting { out: &dir, width: 1 };
            let bad = std::sync::Mutex::new(Some(bad));
            let llm = |_| {
                let bad = bad.lock().expect("no poison in a test").take();
                scripted(bad.unwrap_or_else(|| script::cleanup_turns(script::groups(), script::REPLY)))
            };
            let models = Models { slot: &slot, llm: &llm };
            let jobs = plan_jobs(&[Class::Sonnet], &[Start::Woken], 3, 1.0);
            run_jobs(&sitting, &Budget::new(i64::MAX, 0), jobs, &models).await;
            let (text, misses) = summary(&sitting, NotStarted::default());
            assert_eq!(misses, ["messy-downloads|Woken|Sonnet"], "{text}");
            assert!(text.contains("2 of 3 passed"), "{text}");
        }
    }
}
