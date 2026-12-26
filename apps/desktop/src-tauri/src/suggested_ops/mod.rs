//! The app's side of `cmdr-suggested-ops`: the drive index a selector resolves over, the volume registry
//! behind a group's facts, what a proposal counts and which window hears of it, and the saved servers a
//! server card is checked against. Must-knows: `CLAUDE.md`.

pub(crate) mod analytics;
mod changed;
mod saved_servers;

pub use changed::SuggestionsChanged;
#[cfg(test)]
pub(crate) use saved_servers::from_listing;
pub(crate) use saved_servers::saved_servers_now;

use cmdr_main_db::types::ProposalVerb;
use cmdr_suggested_ops::facts::RunsAs;
use cmdr_suggested_ops::{DriveIndex, SuggestionHost};
use tauri_specta::Event;

/// Connects proposing to the app. Startup only. `moved` hears every move of the pending set before the
/// windows do: `lib.rs` hands in the activity view, which lists every group with where it stands.
pub fn connect(app: &tauri::AppHandle, moved: fn()) {
    let app = app.clone();
    cmdr_suggested_ops::connect(SuggestionHost {
        group_proposed: analytics::group_proposed,
        pending_moved: Box::new(move |pending| {
            moved();
            let _ = SuggestionsChanged::from(pending).emit(&app);
        }),
    });
}

/// The app's live drive index, as a selector resolves over it.
pub(crate) fn drive_index() -> DriveIndex<'static> {
    DriveIndex {
        index: crate::index_host::index(),
        mount_root: |volume_id| crate::search::volumes::mount_root_of(volume_id, None),
    }
}

/// [`runs_as`](cmdr_suggested_ops::facts::runs_as) for a stored group, against the volume registered under its source id.
/// No I/O: a registry lookup and a predicate, so every read can ask it per group.
pub fn source_runs_as(verb: ProposalVerb, source_volume_id: &str) -> Option<RunsAs> {
    let source = crate::volume_registry::get_volume_manager().get(source_volume_id);
    cmdr_suggested_ops::facts::runs_as(verb, source.as_deref())
}

#[cfg(test)]
mod tests;
