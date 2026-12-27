//! The judge's round trip: a rubric, one message holding every take it grades, and its JSON back.

use std::collections::HashSet;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use super::stream_with_retries;
use cmdr_agent::llm::AgentLlm;
use cmdr_agent::llm::types::{CallSettings, ProviderTag, ReasoningEffort};

/// The judge's call: its lowest thinking, room for a JSON answer per take.
pub(crate) const JUDGE_CALL: CallSettings = CallSettings {
    effort: ReasoningEffort::Low,
    max_output_tokens: 8_000,
    model_reasons: Some(true),
};

/// The judge's answer for one take, in an eval's own questions.
pub(crate) trait Take: DeserializeOwned {
    /// Which take it grades, from 1.
    fn take(&self) -> u32;
}

/// Whether the judge's word for a question is yes.
pub(crate) fn said_yes(answer: &str) -> bool {
    answer.trim().eq_ignore_ascii_case("yes")
}

/// One judge call's answer, as a results file holds it.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", bound(deserialize = "V: DeserializeOwned"))]
pub(crate) struct Judgment<V> {
    pub(crate) judge_key: String,
    /// The job key of each take, in take order (take 1 is `keys[0]`).
    pub(crate) keys: Vec<String>,
    /// Exactly one per take, or none at all.
    pub(crate) verdicts: Vec<V>,
    pub(crate) cost_micros: i64,
    /// The judge's reply when it couldn't be read as the rubric's JSON.
    pub(crate) unreadable: Option<String>,
}

impl<V: Take> Judgment<V> {
    /// Each verdict with the job key of the take it grades.
    pub(crate) fn by_key(&self) -> impl Iterator<Item = (&str, &V)> {
        self.verdicts.iter().filter_map(|verdict| {
            let index = usize::try_from(verdict.take()).ok()?.checked_sub(1)?;
            Some((self.keys.get(index)?.as_str(), verdict))
        })
    }
}

/// The takes a readable judgment already graded, by job key: they aren't sent again.
pub(crate) fn judged_keys<V: Take>(judgments: &[Judgment<V>]) -> HashSet<String> {
    let readable = judgments.iter().filter(|judgment| judgment.unreadable.is_none());
    readable
        .flat_map(|judgment| judgment.by_key().map(|(key, _)| key.to_string()).collect::<Vec<_>>())
        .collect()
}

/// The readable judgments; a later one grading the same take wins in a report.
pub(crate) fn readable<V>(judgments: Vec<Judgment<V>>) -> Vec<Judgment<V>> {
    let mut judgments = judgments;
    judgments.retain(|judgment| judgment.unreadable.is_none());
    judgments
}

#[derive(Deserialize)]
#[serde(bound = "V: DeserializeOwned")]
struct Answer<V> {
    takes: Vec<V>,
}

/// What one judge call grades.
pub(crate) struct Takes<'a> {
    pub(crate) rubric: &'a str,
    /// Everything the judge reads, the takes numbered from 1.
    pub(crate) message: &'a str,
    pub(crate) judge_key: String,
    /// The job key of each take, in the message's order.
    pub(crate) keys: Vec<String>,
}

/// Asks the judge (`llm`, Anthropic's `model`) about `takes`, once more when the first answer can't be read.
pub(crate) async fn judge<V: Take>(llm: &dyn AgentLlm, model: &str, takes: Takes<'_>) -> Judgment<V> {
    let mut judgment = Judgment {
        judge_key: takes.judge_key,
        keys: takes.keys,
        verdicts: Vec::new(),
        cost_micros: 0,
        unreadable: None,
    };
    for _ in 0..2 {
        let (result, _) = stream_with_retries(llm, takes.rubric, takes.message, JUDGE_CALL).await;
        let streamed = match result {
            Ok(streamed) => streamed,
            Err(error) => {
                judgment.unreadable = Some(format!("{error:?}"));
                continue;
            }
        };
        let priced = cmdr_agent::pricing::price_call(ProviderTag::Anthropic, model, streamed.usage);
        judgment.cost_micros += priced.cost_micros;
        if let Some(verdicts) = parse(&streamed.text, judgment.keys.len()) {
            return Judgment {
                verdicts,
                unreadable: None,
                ..judgment
            };
        }
        judgment.unreadable = Some(streamed.text);
    }
    judgment
}

/// The rubric's JSON from `reply`, with exactly one verdict per take, 1 to `takes`.
fn parse<V: Take>(reply: &str, takes: usize) -> Option<Vec<V>> {
    let start = reply.find('{')?;
    let end = reply.rfind('}')?;
    let answer: Answer<V> = serde_json::from_str(reply.get(start..=end)?).ok()?;
    let mut got: Vec<u32> = answer.takes.iter().map(Take::take).collect();
    got.sort_unstable();
    let want: Vec<u32> = (1..=u32::try_from(takes).ok()?).collect();
    (got == want).then_some(answer.takes)
}

mod tests {
    use super::*;
    use cmdr_agent::testing::fake::{FakeAgentLlm, ScriptedTurn};

    #[derive(Debug, Deserialize)]
    struct Graded {
        take: u32,
        ok: String,
    }

    impl Take for Graded {
        fn take(&self) -> u32 {
            self.take
        }
    }

    fn says(replies: &[&str]) -> FakeAgentLlm {
        let turns = replies.iter().map(|reply| ScriptedTurn::Say(vec![reply.to_string()]));
        FakeAgentLlm::script(turns.collect())
    }

    #[tokio::test]
    async fn an_answer_missing_a_take_is_asked_for_again_and_then_given_up_on() {
        let short = r#"{"takes":[{"take":1,"ok":"yes"}]}"#;
        let whole = r#"Here you go: {"takes":[{"take":2,"ok":"no"},{"take":1,"ok":" Yes "}]}"#;

        let ask = || Takes {
            rubric: "rubric",
            message: "message",
            judge_key: "test".to_string(),
            keys: vec!["first".to_string(), "second".to_string()],
        };

        let judged = judge::<Graded>(&says(&[short, whole]), "test-model", ask()).await;
        assert_eq!(judged.unreadable, None);
        let said: Vec<(&str, bool)> = judged
            .by_key()
            .map(|(key, verdict)| (key, said_yes(&verdict.ok)))
            .collect();
        assert_eq!(said, [("second", false), ("first", true)]);

        let unread = judge::<Graded>(&says(&[short, short]), "test-model", ask()).await;
        assert_eq!(unread.unreadable.as_deref(), Some(short));
        assert!(unread.verdicts.is_empty());

        assert!(
            judged_keys(std::slice::from_ref(&unread)).is_empty(),
            "it's owed another try"
        );
        assert_eq!(judged_keys(std::slice::from_ref(&judged)).len(), 2);
        assert_eq!(readable(vec![unread, judged]).len(), 1);
    }
}
