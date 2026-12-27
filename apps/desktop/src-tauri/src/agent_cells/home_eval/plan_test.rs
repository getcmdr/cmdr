//! What a run would take, before anything is paid: the turns, and the least they'd cost.

use std::collections::BTreeMap;
use std::fmt::Write;
use std::sync::{Arc, Mutex};

use cmdr_agent::home_eval::run::{Slot, run};
use cmdr_agent::home_eval::{homes, script};
use cmdr_agent::llm::types::{AgentDelta, AgentLlmError, AgentMessage, AgentUsage};
use cmdr_agent::llm::{AgentDeltaStream, AgentLlm, CallSettings};
use cmdr_agent::testing::fake::FakeAgentLlm;
use cmdr_tools::ToolDeclaration;
use futures_util::StreamExt;
use futures_util::future::{BoxFuture, FutureExt};
use tokio_util::sync::CancellationToken;

use super::run_test::Job;

/// The scripted cleanup, reporting what each call would have been billed: the prompt as it stands, all but what the call
/// before it sent read from the provider's cache, and the script's own words.
struct Metered {
    script: FakeAgentLlm,
    sent: Mutex<u32>,
}

fn tokens(value: &impl serde::Serialize) -> u32 {
    let text = serde_json::to_string(value).expect("a prompt serializes");
    u32::try_from(cmdr_agent_tools::estimate_tokens_str(&text)).unwrap_or(u32::MAX)
}

impl AgentLlm for Metered {
    fn respond<'a>(
        &'a self,
        system: &'a str,
        tools: &'a [ToolDeclaration],
        messages: &'a [AgentMessage],
        call: CallSettings,
        cancel: CancellationToken,
    ) -> BoxFuture<'a, Result<AgentDeltaStream, AgentLlmError>> {
        async move {
            let schemas: Vec<_> = tools.iter().map(|tool| (&tool.description, &tool.schema)).collect();
            let prompt = tokens(&system) + tokens(&schemas) + tokens(&messages);
            let cached = std::mem::replace(&mut *self.sent.lock().expect("no poison in a test"), prompt).min(prompt);
            let stream = self.script.respond(system, tools, messages, call, cancel).await?;
            let billed = stream.map(move |delta| match delta {
                Ok(AgentDelta::End { message, stop, .. }) => {
                    let usage = AgentUsage {
                        prompt_tokens: prompt,
                        completion_tokens: tokens(&message),
                        cache_read_tokens: cached,
                        cache_write_tokens: prompt - cached,
                    };
                    Ok(AgentDelta::End { message, stop, usage })
                }
                other => other,
            });
            Ok(billed.boxed())
        }
        .boxed()
    }
}

/// The plan as Markdown, one line per class and start.
pub(super) async fn plan(jobs: &[Job]) -> String {
    let mut groups: BTreeMap<String, Vec<&Job>> = BTreeMap::new();
    for job in jobs {
        groups.entry(job.group_key()).or_default().push(job);
    }
    let home = Arc::new(homes::messy_downloads());
    let mut out = String::from("# What this run would take\n\n");
    let mut total = 0;
    for jobs in groups.values() {
        let job = jobs[0];
        let slot = Slot::recommended(job.class.provider(), job.class.model(), None);
        let record = run(&home, job.start, &slot, &|_| -> Box<dyn AgentLlm> {
            Box::new(Metered {
                script: FakeAgentLlm::script(script::cleanup_turns(script::groups(), script::REPLY)),
                sent: Mutex::new(0),
            })
        })
        .await;
        let cost = record.spent.cost_micros * i64::try_from(jobs.len()).unwrap_or(i64::MAX);
        total += cost;
        let _ = writeln!(
            out,
            "- {} / {:?} / {:?}: {} turns, at least ${:.2} ({} prompt tokens each, {} of them cached)",
            job.home,
            job.class,
            job.start,
            jobs.len(),
            cost as f64 / 1e6,
            record.spent.prompt_tokens,
            record.spent.cache_read_tokens
        );
    }
    let _ = writeln!(
        out,
        "\nAt least ${:.2} in all, the judge not included. It's a floor: it prices the scripted cleanup's five model \
         calls and no thinking, and a real model looks around more (27 and 40 tool calls in the two turns #1918 \
         measured). `CMDR_HOME_EVAL_BUDGET_USD` is what holds the real cost.",
        total as f64 / 1e6
    );
    out
}

mod tests {
    use cmdr_agent::home_eval::run::Start;

    use super::*;
    use crate::agent_cells::home_eval_test::run_test::plan_jobs;
    use crate::model_eval::Class;

    #[tokio::test]
    async fn the_plan_prices_every_turn_and_calls_nobody() {
        let classes = [Class::Sonnet, Class::Opus];
        let jobs = plan_jobs(&classes, &[Start::Asked, Start::Woken], 3, 1.0);
        assert_eq!(jobs.len(), 12);
        let text = plan(&jobs).await;
        let lines: Vec<&str> = text
            .lines()
            .filter(|line| line.starts_with("- messy-downloads"))
            .collect();
        assert_eq!(lines.len(), 4, "{text}");
        for line in lines {
            assert!(
                line.contains("3 turns, at least $") && !line.contains("$0.00"),
                "{line}"
            );
        }
    }
}
