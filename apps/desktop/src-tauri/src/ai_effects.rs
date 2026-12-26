//! What withdrawing cloud AI, or a move in AI's configuration, sets off above `ai`, in one visible list.
//! `ai::effects` tells this module and knows none of its listeners; `lib.rs` connects the two.
//!
//! ❗ The two stops are a security promise: after "Allow cloud AI" goes off, or the organization's policy
//! narrows AI, nothing already running goes on. `ai_effects_test.rs` runs a withdrawal through this list.

use crate::agent::{chat, wake};
use crate::ai::effects::{AiEffects, ProviderPush};

/// The effects, for `ai::effects::connect`.
pub(crate) fn all() -> AiEffects {
    AiEffects {
        stop_turns: Box::new(chat::cancel::cancel_all),
        stop_verdicts: Box::new(crate::about::stop_verdicts),
        // The wake loop's readiness is a cached answer.
        readiness_moved: Box::new(wake::refresh_readiness),
        provider_configured: Box::new(|push| {
            wake::send_control(match push {
                ProviderPush::AtLaunch => wake::WakeControl::ProviderConfigured,
                ProviderPush::Changed => wake::WakeControl::ProviderChanged,
            });
        }),
    }
}

#[cfg(test)]
#[path = "ai_effects_test.rs"]
mod tests;
