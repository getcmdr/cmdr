//! "Tell me about this": the host that gathers a card's facts.
//!
//! `cmdr-about` owns the vocabulary and every rule; this module reads the raw
//! inputs (an `lstat`, a file's first bytes, an xattr, Spotlight, the code
//! signature) and streams the card over a channel. Docs: `CLAUDE.md`, `DETAILS.md`.

pub(crate) mod agent_tool;
pub(crate) mod commands;
mod digest;
mod event;
mod git;
pub(crate) mod handoff;
mod history;
mod image;
mod index;
mod jobs;
mod lookup;
mod model;
mod owner;
pub(crate) mod place;
mod platform;
mod pool;
mod probe;
mod registry;
mod route;
mod session;
mod through;
pub(crate) mod verdict;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod through_tests;

/// For the bindings export alone, which a shipped build doesn't have (`ipc.rs`, `with_uncollected_types`).
#[cfg(any(test, debug_assertions))]
pub use event::AboutEvent;
use route::Started;

/// A card's projection for a test outside this module, through the one door.
#[cfg(test)]
pub(crate) fn model_for_test(card: &cmdr_about::card::AboutCard, path: &str) -> cmdr_about::model::ModelCard {
    model::for_model(card, path, model::gate(path, model::GateReach::NamesOnly))
}

/// Stops the card verdict in flight and leaves its card open: cloud AI turned off, or the
/// organization's policy narrowed (`ai_effects.rs` lists it).
/// Returns how many it stopped.
pub(crate) fn stop_verdicts() -> usize {
    verdict::stop_all()
}

/// Stops every card's gathering, verdicts included: the app is quitting.
pub(crate) fn cancel_all() {
    #[cfg(test)]
    crate::test_support::note_effect("about cards stopped");
    let stopped = registry::REGISTRY.cancel_all();
    if stopped > 0 {
        log::debug!(target: "about", "stopped {stopped} card(s) on quit");
    }
}
