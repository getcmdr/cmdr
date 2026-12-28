//! The cleanup eval on real models: whole turns over the synthetic homes of `cmdr_agent::home_eval`, with the shipped
//! prompt and tools, scored in plain code. A judge reads only the prose. What a home holds, and what counts as a
//! mistake: `crates/cmdr-agent/DETAILS.md` § The cleanup eval. The runner, the resume, the budget, and the judge's
//! round trip are `model_eval`'s, shared with the card verdict's eval.
//!
//! See what a run would take first. It's free and needs no key:
//!
//! ```sh
//! CMDR_HOME_EVAL_STAGES=plan CMDR_HOME_EVAL_OUT=/tmp/home-eval \
//!   cargo nextest run -p cmdr --lib --run-ignored only agent_cells::home_eval_test::home_eval --no-capture
//! ```
//!
//! Then run it, with `ANTHROPIC_API_KEY=$(secret ANTHROPIC_API_KEY_CMDR_DEV)` and `CMDR_HOME_EVAL_BUDGET_USD=<dollars>`
//! in place of the stage. ❗ Real calls and real money. The budget has no default, on purpose.
//!
//! Knobs (all optional but the budget): `CMDR_HOME_EVAL_CLASSES` (`haiku,sonnet,opus`; default `sonnet`),
//! `CMDR_HOME_EVAL_STARTS` (`asked,woken`; default both), `CMDR_HOME_EVAL_RUNS` (the repeat count per class and start,
//! default 3), `CMDR_HOME_EVAL_RUN_SCALE` (that count times this, at least one), `CMDR_HOME_EVAL_JOBS` (turns in
//! flight, default 2), `CMDR_HOME_EVAL_STAGES` (`run,judge`; default both; neither writes the report again from
//! what's there). A rerun into the same folder skips the runs and judgments already there, tries the ones that ended
//! without an answer again, and counts what they all cost against the budget.
//!
//! Writes `runs.jsonl` (every staged group, call, reply, and note), `judgments.jsonl`, and `summary.md`, and fails when
//! a class and start pair misses the bar: **every run passes `Score::passes`**, so one mistake in any repeat is a miss,
//! and so is a turn the budget kept from starting.
//! The judge moves no bar. Read each of its flags yourself: it's a model too.

#[path = "home_eval/judge_test.rs"]
mod judge_test;
#[path = "home_eval/plan_test.rs"]
mod plan_test;
#[path = "home_eval/report_test.rs"]
mod report_test;
#[path = "home_eval/run_test.rs"]
mod run_test;

use std::collections::HashMap;

use cmdr_agent::home_eval::run::{Slot, Start};
use cmdr_agent::llm::AgentLlm;
use cmdr_agent::llm::types::AgentUsage;
use cmdr_agent::pricing;

use crate::model_eval::{Budget, Caller, Class, JUDGE_CALL, ask_provider, env_list, env_number, out_dir, run_scale};
use judge_test::judge_runs;
use run_test::{Models, Sitting, plan_jobs, run_jobs};

fn start_named(word: &str) -> Option<Start> {
    match word.trim() {
        "asked" => Some(Start::Asked),
        "woken" => Some(Start::Woken),
        _ => None,
    }
}

/// Whether the budget can count what `class` spends: a model with no price row meters as free, so no cap would hold it.
fn is_priced(class: Class) -> bool {
    pricing::price_call(class.provider(), class.model(), AgentUsage::default()).priced
}

/// A class this eval runs: the cloud ones. A local model's window is its server's, which nothing here starts.
fn cloud_class(word: &str) -> Option<Class> {
    Class::parse(word).filter(|class| *class != Class::Local)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "real API calls and real money; see the module doc"]
async fn home_eval() {
    let out = out_dir("CMDR_HOME_EVAL_OUT", "cmdr-home-eval");
    let classes = env_list("CMDR_HOME_EVAL_CLASSES", cloud_class, vec![Class::Sonnet]);
    let starts = env_list("CMDR_HOME_EVAL_STARTS", start_named, vec![Start::Asked, Start::Woken]);
    let stages = std::env::var("CMDR_HOME_EVAL_STAGES").unwrap_or_else(|_| "run,judge".to_string());
    let runs = env_number("CMDR_HOME_EVAL_RUNS").unwrap_or(3);
    let jobs = plan_jobs(&classes, &starts, runs, run_scale("CMDR_HOME_EVAL_RUN_SCALE"));
    if stages.contains("plan") {
        std::fs::write(out.join("plan.md"), plan_test::plan(&jobs).await).expect("write the plan");
        log::info!(target: "home_eval", "plan: {}", out.join("plan.md").display());
        return;
    }

    let sitting = Sitting {
        out: &out,
        width: env_number("CMDR_HOME_EVAL_JOBS").unwrap_or(2),
    };
    let mut not_started = report_test::NotStarted::default();
    if stages.contains("run") || stages.contains("judge") {
        let dollars: f64 = env_number("CMDR_HOME_EVAL_BUDGET_USD").expect("name a CMDR_HOME_EVAL_BUDGET_USD");
        #[allow(clippy::cast_possible_truncation, reason = "a budget is a few dollars")]
        let budget = Budget::new((dollars * 1e6) as i64, sitting.spent());
        for class in classes.iter().copied().chain([Class::Opus]) {
            assert!(
                is_priced(class),
                "{} has no price, so the budget can't hold it",
                class.model()
            );
        }
        let key = crate::ai::smoke_providers::api_key(&crate::ai::smoke_providers::ANTHROPIC);
        if stages.contains("run") {
            let asked = ask_provider(&key).await;
            let sized = |class: Class| Slot::recommended(class.provider(), class.model(), asked.report(class).as_ref());
            let slots: HashMap<Class, Slot> = classes.iter().map(|class| (*class, sized(*class))).collect();
            let models = Models {
                slot: &|class| slots[&class].clone(),
                llm: &|class| -> Box<dyn AgentLlm> { Caller::cloud(class, &key, slots[&class].call).llm },
            };
            not_started.turns = run_jobs(&sitting, &budget, jobs, &models).await;
        }
        if stages.contains("judge") {
            let judge = Caller::cloud(Class::Opus, &key, JUDGE_CALL);
            not_started.judge_calls = judge_runs(&sitting, &budget, judge.llm.as_ref(), Class::Opus.model()).await;
        }
    }

    let (summary, misses) = report_test::summary(&sitting, not_started);
    std::fs::write(out.join("summary.md"), summary).expect("write the summary");
    log::info!(target: "home_eval", "summary: {}", out.join("summary.md").display());
    assert!(
        misses.is_empty(),
        "these missed the bar (every finding is in summary.md): {misses:?}"
    );
}

#[test]
fn every_class_the_eval_runs_has_a_price() {
    for word in ["haiku", "sonnet", "opus"] {
        assert!(cloud_class(word).is_some_and(is_priced), "{word}");
    }
}
