//! The live search a host runs for the `search` tool: the host's index and its walk, and its
//! home folder. The crate hands it a typed query and gets back the folded answer; routing the query
//! to its one volume, loading the arena, and walking what the index can't answer for are the
//! host's.

use std::sync::Arc;
use std::time::Duration;

use cmdr_search::SearchQuery;
use cmdr_search::run::LiveAnswer;

use super::GrantedGround;

/// Why a search couldn't start. Typed, so the tool branches on the variant, never on the words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LiveSearchError {
    /// The query's scope names paths on more than one volume (`volume_ids`, first-seen order); a
    /// search covers one drive at a time.
    ScopeSpansVolumes {
        /// Every volume the scope's paths live on.
        volume_ids: Vec<String>,
    },
    /// The run's thread wouldn't spawn. The message is the whole sentence.
    CouldntStart(String),
}

/// The host's live search, a fact source: it reports what a run found and the home
/// folder `~` means (dates read the host's one calendar, [`Host::days`](super::Host::days)).
pub trait LiveSearch: Send + Sync {
    /// Run `query` and wait up to `budget` for its answer. `on_index` is the index a placement
    /// already chose (`None` routes by the query's scope). Blocking: call it on the runtime's
    /// blocking pool. Returning doesn't stop the walk, and what it finds is kept for a while,
    /// so the same search run again continues from where this one left off.
    fn run(&self, query: SearchQuery, on_index: Option<&str>, budget: Duration) -> Result<LiveAnswer, LiveSearchError>;

    /// [`run`](Self::run) for a caller working under a grant: the index's answer over what `ground` holds, and the
    /// folders in it the index doesn't cover, so the answer can say what it couldn't search. ❗ Nothing outside
    /// is matched, counted, waited for, or named, and no folder comes with a size. Nothing is walked.
    fn run_within(
        &self,
        query: SearchQuery,
        on_index: Option<&str>,
        budget: Duration,
        ground: Arc<dyn GrantedGround>,
    ) -> Result<(LiveAnswer, Vec<String>), LiveSearchError>;

    /// The volume whose index a [`run`](Self::run) of `query` would answer from, `None` when that
    /// run would refuse. Asked before the run, so how the index stood when its rows were read is
    /// known.
    fn volume_of(&self, query: &SearchQuery, on_index: Option<&str>) -> Option<String>;

    /// This machine's home folder, as an app path: what `~` in a scope means.
    fn home_dir(&self) -> Option<String>;
}
