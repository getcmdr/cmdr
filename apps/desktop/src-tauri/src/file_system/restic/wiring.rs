//! The parked hub every restic view shares, and the memo question the agent's
//! rename plan asks without probing a mount.

use std::sync::{Arc, OnceLock};

use cmdr_fs::app_path::AppPath;
use cmdr_fs::restic_view::restic_route_candidates;
use cmdr_restic::ResticRepos;

static REPOS: OnceLock<Arc<ResticRepos>> = OnceLock::new();

/// The app's one restic hub: passwords, opened repos, loaded indexes, and which
/// folders are repos.
///
/// ❗ Parked once, ❌ never rebuilt: a second hub would forget every password and
/// load every index twice. A `ResticVolume` carries the hub it was built over,
/// so the routing LRU dropping a volume loses nothing. Built on first use, which
/// is a listing, so the app's volume host is installed by then.
pub fn repos() -> &'static Arc<ResticRepos> {
    REPOS.get_or_init(|| Arc::new(ResticRepos::new(crate::volume_host::host())))
}

/// The most entries a repo's own folder listing can hold for this to read it.
/// A repo root holds six (`config`, `data`, `index`, `keys`, `snapshots`,
/// `locks`), plus whatever Finder or a sync tool leaves beside them; a folder
/// past this isn't a repo, and reading on would cost a big folder's whole
/// listing.
pub(super) const MAX_REPO_ROOT_ENTRIES: usize = 32;

/// Whether `path` on `volume_id` sits at or inside the view of a repo the hub
/// has CONFIRMED, from its memo alone: zero I/O, for the agent's rename plan,
/// which names a row's own problem before it stats anything. A repo a pane
/// opened is covered (its route confirmed it); a plan may also name a view the
/// hub never met, which answers `false`. That stays safe: the plan's stat goes
/// through the plain volume, finds nothing there (a view isn't on disk), and
/// words a plan where nothing exists by the view
/// (`crates/cmdr-tools/src/propose/rename/rows.rs`, `MissingUnderSnapshots`); apply's
/// `is_a_view_row` refuses such a row regardless.
pub fn memo_says_in_a_restic_view(volume_id: &str, path: &AppPath) -> bool {
    restic_route_candidates(path).any(|repo_root| repos().serves_confirmed_at(volume_id, repo_root) == Some(true))
}
