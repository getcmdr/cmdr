//! The app's answer to the agent tools' `LiveSearch` seam: the search host's one live run
//! (`search::run_live_collected`: the index half, then the walk, folded into one answer), and this
//! machine's home folder (the calendar is the host's `days`).

use std::time::Duration;

use cmdr_agent_tools::{LiveSearch, LiveSearchError};
use cmdr_search::SearchQuery;
use cmdr_search::run::LiveAnswer;

use crate::search::{self, CollectedSearchError, ScopeError};

/// The app's live search.
pub(super) struct AppLiveSearch;

impl LiveSearch for AppLiveSearch {
    fn run(&self, query: SearchQuery, on_index: Option<&str>, budget: Duration) -> Result<LiveAnswer, LiveSearchError> {
        search::run_live_collected(query, on_index, budget).map_err(|error| match error {
            CollectedSearchError::ScopeSpansVolumes(ScopeError::SpansMultipleVolumes { volume_ids }) => {
                LiveSearchError::ScopeSpansVolumes { volume_ids }
            }
            CollectedSearchError::CouldntStart(message) => LiveSearchError::CouldntStart(message),
        })
    }

    fn volume_of(&self, query: &SearchQuery, on_index: Option<&str>) -> Option<String> {
        search::volume_searched(query, on_index)
    }

    fn home_dir(&self) -> Option<String> {
        search::host_home_dir()
    }
}
