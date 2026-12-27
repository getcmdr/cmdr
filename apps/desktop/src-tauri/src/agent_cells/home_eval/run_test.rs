//! The runs: the plan of them, one after another into the results folder, and what's still owed.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use cmdr_agent::home_eval::homes;
use cmdr_agent::home_eval::run::{Ending, Record, Slot, Start, run};
use cmdr_agent::llm::AgentLlm;
use serde::{Deserialize, Serialize};

use super::judge_test::Judgment;
use crate::model_eval::{Attempt, Budget, Class, Lines, done_keys, in_flight, latest, read_lines, scaled_runs};

/// One turn to run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Job {
    pub(super) home: String,
    pub(super) start: Start,
    pub(super) class: Class,
    pub(super) run: u32,
}

impl Job {
    /// What its repeats share: what the bar holds, and what one judge call covers.
    pub(super) fn group_key(&self) -> String {
        format!("{}|{:?}|{:?}", self.home, self.start, self.class)
    }

    pub(super) fn key(&self) -> String {
        format!("{}|{}", self.group_key(), self.run)
    }
}

/// Every turn `runs` repeats of each class and start ask for, scaled.
pub(super) fn plan_jobs(classes: &[Class], starts: &[Start], runs: u32, scale: f64) -> Vec<Job> {
    let home = homes::messy_downloads().description.name;
    let mut jobs = Vec::new();
    for &class in classes {
        for &start in starts {
            jobs.extend((1..=scaled_runs(runs, scale)).map(|run| Job {
                home: home.to_string(),
                start,
                class,
                run,
            }));
        }
    }
    jobs
}

/// One finished turn, as `runs.jsonl` holds it. The score isn't in it: a report works it out again, so a corrected
/// scorer reads old runs.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Ran {
    pub(super) job: Job,
    pub(super) model: String,
    pub(super) record: Record,
}

impl Attempt for Ran {
    fn key(&self) -> String {
        self.job.key()
    }

    fn failed(&self) -> bool {
        matches!(self.record.ending, Ending::Failed(_))
    }
}

/// The models a sitting talks to.
pub(super) struct Models<'a> {
    pub(super) slot: &'a dyn Fn(Class) -> Slot,
    pub(super) llm: &'a dyn Fn(Class) -> Box<dyn AgentLlm>,
}

/// One go at a results folder.
pub(super) struct Sitting<'a> {
    pub(super) out: &'a Path,
    /// Turns, or judge calls, in flight.
    pub(super) width: usize,
}

impl Sitting<'_> {
    /// Every try so far, the ones that ended without an answer included.
    pub(super) fn tries(&self) -> Vec<Ran> {
        read_lines(&self.out.join("runs.jsonl"))
    }

    /// The last word on each job.
    pub(super) fn runs(&self) -> Vec<Ran> {
        latest(self.tries())
    }

    pub(super) fn judgments(&self) -> Vec<Judgment> {
        read_lines(&self.out.join("judgments.jsonl"))
    }

    pub(super) fn lines(&self, name: &str) -> Lines {
        Lines::open(&self.out.join(name))
    }

    /// What the folder cost so far, tries that came to nothing included.
    pub(super) fn spent(&self) -> i64 {
        let runs: i64 = self.tries().iter().map(|ran| ran.record.spent.cost_micros).sum();
        let judged: i64 = self.judgments().iter().map(|judgment| judgment.cost_micros).sum();
        runs + judged
    }
}

/// Runs what `jobs` still owe the folder, and answers how many the budget kept from starting.
pub(super) async fn run_jobs(sitting: &Sitting<'_>, budget: &Budget, jobs: Vec<Job>, models: &Models<'_>) -> usize {
    let done = done_keys(&sitting.tries());
    let owed: Vec<Job> = jobs.into_iter().filter(|job| !done.contains(&job.key())).collect();
    log::info!(target: "home_eval", "{} turns to run ({} already done)", owed.len(), done.len());
    let lines = sitting.lines("runs.jsonl");
    let home = Arc::new(homes::messy_downloads());
    let not_started = AtomicUsize::new(0);
    let (lines, home, kept) = (&lines, &home, &not_started);
    in_flight(owed, sitting.width, |job| async move {
        if !budget.admits() {
            kept.fetch_add(1, Ordering::Relaxed);
            return;
        }
        let slot = (models.slot)(job.class);
        let class = job.class;
        let record = run(home, job.start, &slot, &|_| (models.llm)(class)).await;
        budget.note(record.spent.cost_micros);
        lines.push(&Ran {
            job,
            model: slot.model,
            record,
        });
    })
    .await;
    not_started.into_inner()
}

#[cfg(test)]
pub(super) mod tests {
    use std::sync::Mutex;

    use cmdr_agent::home_eval::script;
    use cmdr_agent::llm::types::AgentUsage;
    use cmdr_agent::testing::fake::{FakeAgentLlm, ScriptedTurn};

    use super::*;
    use crate::test_support::TestDir;

    /// The scripted cleanup, each call costing the same.
    pub(in super::super) fn scripted(turns: Vec<ScriptedTurn>) -> Box<dyn AgentLlm> {
        let usage = AgentUsage {
            prompt_tokens: 10_000,
            completion_tokens: 100,
            ..AgentUsage::default()
        };
        let turns = turns.into_iter().map(|turn| (turn, usage)).collect();
        Box::new(FakeAgentLlm::script_with_usage(turns))
    }

    pub(in super::super) fn slot(class: Class) -> Slot {
        Slot::recommended(class.provider(), class.model(), None)
    }

    fn right() -> Vec<ScriptedTurn> {
        script::cleanup_turns(script::groups(), script::REPLY)
    }

    const NO_CAP: i64 = i64::MAX;

    /// An interrupted run resumes: what's done isn't paid for twice, and a try that came to nothing is made again.
    #[tokio::test]
    async fn a_second_sitting_runs_only_what_the_first_one_owes() {
        let dir = TestDir::new("home-eval-resume");
        let sitting = Sitting { out: &dir, width: 2 };
        let jobs = || plan_jobs(&[Class::Sonnet], &[Start::Asked, Start::Woken], 2, 1.0);
        let built = Mutex::new(0);
        // The first of the four never answers.
        let first = |_| {
            let mut built = built.lock().expect("no poison in a test");
            *built += 1;
            scripted(if *built == 1 { Vec::new() } else { right() })
        };
        let models = Models {
            slot: &slot,
            llm: &first,
        };
        assert_eq!(run_jobs(&sitting, &Budget::new(NO_CAP, 0), jobs(), &models).await, 0);
        assert_eq!(sitting.runs().iter().filter(|ran| ran.failed()).count(), 1);

        let again = Mutex::new(0);
        let second = |_| {
            *again.lock().expect("no poison in a test") += 1;
            scripted(right())
        };
        let models = Models {
            slot: &slot,
            llm: &second,
        };
        run_jobs(&sitting, &Budget::new(NO_CAP, 0), jobs(), &models).await;
        assert_eq!(*again.lock().expect("no poison in a test"), 1, "only the failed one");
        assert_eq!((sitting.tries().len(), sitting.runs().len()), (5, 4));
        assert!(sitting.runs().iter().all(|ran| !ran.failed()));
    }

    /// The cap counts earlier sittings, and what it stops is said rather than reported as run.
    #[tokio::test]
    async fn the_budget_keeps_the_next_turn_from_starting() {
        let dir = TestDir::new("home-eval-budget");
        let sitting = Sitting { out: &dir, width: 1 };
        let llm = |_| scripted(right());
        let models = Models { slot: &slot, llm: &llm };
        let jobs = || plan_jobs(&[Class::Sonnet], &[Start::Asked], 4, 1.0);

        let one = vec![jobs().remove(0)];
        run_jobs(&sitting, &Budget::new(NO_CAP, 0), one, &models).await;
        let each = sitting.spent();
        assert!(each > 0, "a listed model has a price");

        // Room for one more on top of the one that's there.
        let budget = Budget::new(each * 2, sitting.spent());
        assert_eq!(run_jobs(&sitting, &budget, jobs(), &models).await, 2);
        assert_eq!((sitting.runs().len(), sitting.spent()), (2, each * 2));
    }
}
