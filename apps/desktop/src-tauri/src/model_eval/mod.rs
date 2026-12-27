//! What every eval on real models shares: the models it calls, a results folder an interrupted run resumes from, the
//! knobs that size a run to a budget, the judge's round trip, and the numbers of a report. Two evals stand on it:
//! `about/verdict/eval_test.rs` (the card's AI take) and `agent_cells/home_eval_test.rs` (the cleanup). Each keeps its
//! own corpus, plan, rubric, bar, and report.
//!
//! Compiled for tests alone. Nothing here calls a provider unless an `#[ignore]`d test hands it a key.

mod calls_test;
mod judge_test;
mod records_test;
mod report_test;
mod runner_test;

pub(crate) use calls_test::{Caller, Class, ask_provider, stream_with_retries};
pub(crate) use judge_test::{JUDGE_CALL, Judgment, Take, Takes, judge, judged_keys, readable, said_yes};
pub(crate) use records_test::{Attempt, Lines, done_keys, env_list, env_number, latest, out_dir, read_lines};
pub(crate) use report_test::{pct, percentile, spend_section};
pub(crate) use runner_test::{Budget, in_flight, run_scale, scaled_runs};
