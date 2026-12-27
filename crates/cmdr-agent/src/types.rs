//! The assistant's own typed words: what a sweep's answers come to for the follow-up turn, and the
//! token-backed enums of the activity view's table. The words the tools and `ai` speak too are
//! `cmdr_main_db::types`.

use cmdr_main_db::token_enum;
use cmdr_main_db::types::{ProposalDecision, TurnOrigin};

/// What the user answered across one sweep.
///
/// ⚠️ **One sweep, ❌ never one group.** "Reject all" over an eight-group sweep is eight
/// rejections, and a follow-up turn each would be eight model calls serialized behind one
/// conversation lock. The sweep is the unit the user experienced as one decision.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ProposalOutcomes {
    pub decisions: Vec<ProposalDecision>,
}

impl ProposalOutcomes {
    /// The sweep as the MODEL reads it: what the user answered, and what to do about it. Empty
    /// renders empty, never a header saying nothing happened: that would spend budget to say
    /// nothing.
    ///
    /// ⚠️ **The instruction lives in this turn's opener (`crates/cmdr-agent/src/prompts/followup.md`), not in
    /// the system prompt.** This block opens exactly one kind of turn, and the system prompt
    /// rides the cached prefix of every turn the rail and every wake ever run. A permanent tax
    /// on all of them, to steer one, is the wrong trade.
    ///
    /// ❌ Never render this into the UI. It is deliberately English and deliberately shaped for
    /// a prompt; the rail says the same numbers in the user's own language.
    pub fn render(&self) -> String {
        if self.decisions.is_empty() {
            return String::new();
        }
        let decisions: String = self
            .decisions
            .iter()
            .map(|decision| format!("{}\n", decision.render()))
            .collect();
        crate::prompts::followup(&decisions)
    }

    /// Every path the block mentions, in order. The follow-up message's FTS text: the display
    /// names are the user's own data rather than authored copy.
    pub(crate) fn paths(&self) -> Vec<&str> {
        self.decisions.iter().map(|decision| decision.what.as_str()).collect()
    }
}

token_enum! {
    /// What one `agent_activity` row records (v17): only what no other store holds. The activity
    /// view's other entries come from the proposal spine, the operation log, and the security log
    /// (`crates/cmdr-agent/src/activity/DETAILS.md`).
    pub(crate) enum ActivityKind {
        /// A tool read file contents, or text derived from them (a picture's index text).
        FileRead => "file_read",
        /// The agent wrote or edited a file in its memory folder.
        MemoryWrite => "memory_write",
        /// A wake looked and chose to say nothing, so it left no thread.
        QuietWake => "quiet_wake",
    }
}

token_enum! {
    /// Who did what an `agent_activity` row records.
    pub(crate) enum ActivityActor {
        /// Ask Cmdr, the in-app agent.
        AskCmdr => "ask_cmdr",
        /// An outside MCP client. Its rows carry the client's own name once it can give one (#1213).
        OutsideClient => "outside_client",
    }
}

token_enum! {
    /// Which kind of Ask Cmdr turn did it: the activity view's word for a [`TurnOrigin`].
    pub enum ActivityTrigger {
        /// The user asked in the rail.
        Chat => "chat",
        /// The proactive loop started it on its own.
        Wake => "wake",
        /// The follow-up turn after the user turned a sweep down.
        FollowUp => "follow_up",
    }
}

impl ActivityTrigger {
    /// The trigger a turn of `origin` records. A resumed thread is the user's, like a typed one.
    pub fn of(origin: TurnOrigin) -> Self {
        match origin {
            TurnOrigin::Text | TurnOrigin::Resume => ActivityTrigger::Chat,
            TurnOrigin::Wake => ActivityTrigger::Wake,
            TurnOrigin::Outcomes => ActivityTrigger::FollowUp,
        }
    }
}

token_enum! {
    /// Where the text a read produced went. The activity view's answer to "did the provider see
    /// it?", never the text itself.
    pub enum TextReach {
        /// To a cloud AI provider, which is what the cloud AI consent covers.
        CloudProvider => "cloud_provider",
        /// To a model on this Mac (a local server): it never left.
        LocalModel => "local_model",
        /// To the outside client that asked.
        OutsideClient => "outside_client",
        /// The tool answered no file text at all (`find_copies` answers places and counts).
        NoText => "no_text",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cmdr_main_db::types::{ProposalOutcomeKind, ProposalVerb};

    fn decision(outcome: ProposalOutcomeKind) -> ProposalDecision {
        ProposalDecision {
            verb: ProposalVerb::Trash,
            what: "/Users/test_user_13/Downloads/*.dmg".to_string(),
            ops: 12,
            outcome,
            protocol: None,
            files: Vec::new(),
            reason: None,
        }
    }

    /// The follow-up turn's opener says what happened AND what to do about it: the instruction
    /// lives here rather than in the system prompt, which every other turn would pay for.
    #[test]
    fn the_follow_up_prompt_asks_for_a_lesson_rather_than_only_reporting() {
        let rendered = ProposalOutcomes {
            decisions: vec![decision(ProposalOutcomeKind::Rejected)],
        }
        .render();

        assert!(rendered.contains("turned down: trash"), "{rendered}");
        assert!(rendered.contains("memory_write"), "{rendered}");
    }

    /// An empty block renders empty, never a header saying nothing happened: a turn that spent
    /// budget to report silence is exactly what the wake path already refuses to do.
    #[test]
    fn an_empty_block_says_nothing_at_all() {
        assert_eq!(ProposalOutcomes { decisions: Vec::new() }.render(), "");
    }
}
