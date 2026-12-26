//! What the app above `ai` does when cloud AI is withdrawn or AI's configuration moves. This module
//! knows none of the listeners: the app hands [`connect`] one list (`crate::ai_effects`) at launch, the
//! way `managed_policy::init` takes its own.
//!
//! ❗ **Two of these stop work on a person's say-so**, so nobody connected means a "no" that doesn't
//! stop anything. That can't happen in the app (`ai_effects.rs`'s tests hold the call and its place in
//! `setup()`), and if it ever does it's logged as an error.

use std::sync::OnceLock;

/// The app's side of each moment AI reports. ❗ A stop is over when it returns, and answers how many it
/// ended: a withdrawal waits for it before anyone hears that cloud AI is off.
pub struct AiEffects {
    /// Ends every running Ask Cmdr turn, rail and wake alike, the queued ones included.
    pub stop_turns: Box<dyn Fn() -> usize + Send + Sync>,
    /// Ends the "Tell me about this" verdict in flight.
    pub stop_verdicts: Box<dyn Fn() -> usize + Send + Sync>,
    /// Whether a send would go through may have changed: consent, the policy, or the provider moved.
    pub readiness_moved: Box<dyn Fn() + Send + Sync>,
    /// The provider was configured, after the `readiness_moved` for it.
    pub provider_configured: Box<dyn Fn(ProviderPush) + Send + Sync>,
}

/// Which push of the AI settings this is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderPush {
    /// The run's first: the launch pushing the settings it quit with, so nothing changed.
    AtLaunch,
    /// The person changed something: a key, a model, the provider.
    Changed,
}

static EFFECTS: OnceLock<AiEffects> = OnceLock::new();

/// Connects the app's effects. `lib.rs` calls it ahead of the managed policy, whose narrowing stops the
/// same calls, and ahead of anything that could start one. The first call wins, and a second is a
/// wiring mistake: its stops would never run.
pub fn connect(effects: AiEffects) {
    if EFFECTS.set(effects).is_err() {
        crate::log_error!(target: "ai::effects", "the AI effects were already connected, so this list never runs");
    }
}

/// The connected effects. `None` is a wiring mistake, said out loud with what goes undone.
fn connected(undone: &str) -> Option<&'static AiEffects> {
    let effects = EFFECTS.get();
    if effects.is_none() {
        crate::log_error!(target: "ai::effects", "nobody connected the AI effects, so {undone}");
    }
    effects
}

/// What [`stop_calls`] ended.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Stopped {
    pub turns: usize,
    /// Folder suggestions, search and selection translations, and model-list refreshes.
    pub requests: usize,
    pub verdicts: usize,
}

/// Ends every in-flight AI call, in this order: turns, `ai`'s own requests, the card's verdict.
pub(super) fn stop_calls() -> Stopped {
    let effects = connected("running turns and verdicts weren't stopped");
    Stopped {
        turns: effects.map_or(0, |effects| (effects.stop_turns)()),
        requests: super::stream_registry::cancel_all(),
        verdicts: effects.map_or(0, |effects| (effects.stop_verdicts)()),
    }
}

pub(super) fn readiness_moved() {
    if let Some(effects) = connected("the wake loop's readiness is stale") {
        (effects.readiness_moved)();
    }
}

pub(super) fn provider_configured(push: ProviderPush) {
    if let Some(effects) = connected("the wake loop didn't hear about the provider") {
        (effects.provider_configured)(push);
    }
}

#[cfg(test)]
#[path = "effects_test.rs"]
mod tests;
