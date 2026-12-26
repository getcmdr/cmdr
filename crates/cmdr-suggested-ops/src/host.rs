//! What the host does when something is proposed or the pending set moves. This crate knows no window and
//! no analytics: the host hands [`connect`] both at launch.

use std::sync::OnceLock;

use cmdr_main_db::types::ProposalVerb;

use crate::pending_move::PendingMove;

/// The host's side of each moment this crate reports.
pub struct SuggestionHost {
    /// A group was proposed, with its verb and how many ops it holds. An amend isn't one.
    pub group_proposed: fn(ProposalVerb, usize),
    /// The pending set moved.
    pub pending_moved: Box<dyn Fn(PendingMove) + Send + Sync>,
}

/// `None` before [`connect`], which is most unit tests.
static HOST: OnceLock<SuggestionHost> = OnceLock::new();

/// Connects the host. Startup only, before anything can propose. The first call wins.
pub fn connect(host: SuggestionHost) {
    if HOST.set(host).is_err() {
        log::warn!(target: "agent::suggested_ops", "the suggestions were connected twice; keeping the first");
    }
}

pub(crate) fn group_proposed(verb: ProposalVerb, op_count: usize) {
    if let Some(host) = connected("a proposed group isn't counted") {
        (host.group_proposed)(verb, op_count);
    }
}

pub(crate) fn pending_moved(moved: PendingMove) {
    if let Some(host) = connected("no window hears that the suggestions changed") {
        (host.pending_moved)(moved);
    }
}

/// The connected host, or `None` with what's lost logged: in the app, that's a launch that forgot [`connect`].
fn connected(lost: &str) -> Option<&'static SuggestionHost> {
    let host = HOST.get();
    if host.is_none() {
        log::error!(target: "agent::suggested_ops", "nothing connected the suggestions at launch, so {lost}");
    }
    host
}
