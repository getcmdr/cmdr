//! Fixtures for driving the engine in a test: an engine of the test's own
//! ([`TestEngine`]), one fake per seam, listings put straight into a cache
//! ([`TestListing`]), and volumes whose answers a test scripts.
//!
//! A test inside the engine builds its own [`TestEngine`] and shares nothing.
//! A test in the host that drives the host's one installed engine uses the
//! same [`TestListing`] over that engine, where the unique id and the end on
//! drop are what keep tests apart.

mod engine;
mod events;
mod listing;
mod observers;
mod tags;
mod volumes;

#[cfg(test)]
pub(crate) use engine::replace_entries;
pub use engine::{
    FakeMountTable, FakeVolumes, FixedLocale, RecordingLeases, RouteCheck, TestEngine, TestEngineBuilder, app_text,
    collator_for, decorate, full_refresh, hold_diffs, pending_changes, publish_replacement, read_to_end, request,
};
pub use events::RecordingEvents;
pub use listing::{ListingAt, TestListing, TestListingGuard};
pub use observers::{Heard, RecordingObserver, StaticOverlay};
pub use tags::FakeTags;
pub use volumes::{ScriptedListVolume, ScriptedRead, SpelledVolume, WatchCoverageVolume};

/// A listing id for a test's own listing, from any text. Its own door, so a search for
/// [`ListingId::from_wire`](crate::ListingId::from_wire) finds only ids that really came
/// from the frontend.
pub fn test_listing_id(id: &str) -> crate::ListingId {
    crate::ListingId::from_wire(id)
}

/// A listing id no other test in this process or a parallel one uses, `tag` in it for a
/// readable log: what the frontend's fresh id is to a pane.
pub fn unique_listing_id(tag: &str) -> crate::ListingId {
    test_listing_id(&cmdr_fs::testing::unique_test_id(tag))
}

/// `text`, a canonical app path a test names (a `const` the `app_path!` literal form can't take).
#[cfg(test)]
pub(crate) fn app(text: &str) -> &cmdr_fs::app_path::AppPath {
    cmdr_fs::app_path::AppPath::from_normalized(text).expect("a canonical app path")
}

/// `name` inside the canonical app path `dir`, joined by the app path's own join, so a
/// test builds the path a volume lists on every OS (`Path::join` adds `\` on Windows).
#[cfg(test)]
pub(crate) fn app_child(dir: &str, name: &str) -> cmdr_fs::app_path::AppPathBuf {
    use cmdr_fs::app_path::{AppName, PathArithmetic};
    let name = AppName::from_app_spelling(name).expect("one plain name");
    app(dir).join(name).expect("joins")
}

/// A read's cancel token and stall watch, as `Listings::streaming_state` hands
/// it out.
pub use crate::streaming::StreamingListingState;
