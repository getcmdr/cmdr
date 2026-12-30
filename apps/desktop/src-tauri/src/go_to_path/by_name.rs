//! "Go to folder" by name: what the app hands the ranking (`cmdr_fs::go_to_name`), and what a
//! row's × does. The order itself is decided there.
//!
//! ❗ **A keystroke must never wake a drive.** Whether a visited folder or a recent is still there is looked
//! up on the boot disk alone (`about::place`'s walk); on any other drive or share it stays in the list,
//! and going there says what's true.
//!
//! ❗ **Nor may it wait for one.** Reading the visits gets [`VISITS_BUDGET`]; past that the
//! answer comes without them and says so, and the dialog asks again with `wait`.

use std::cell::LazyCell;
use std::sync::Arc;
use std::time::{Duration, Instant};

use cmdr_agent_tools::place::{from_store_path, to_store_path};
use cmdr_fs::app_path::{AppPath, AppPathBuf, PathKind};
use cmdr_fs::deadline::timeout_detached_typed;
use cmdr_fs::go_to_name::{
    FoundPlace, Known, NamedHere, NamedPlace, PlaceKind, Ranked, Recent, Visited, matching_on_screen, rank,
};
use cmdr_fs::volume::{BackendKind, DEFAULT_VOLUME_ID, Volume, VolumeId};
use cmdr_listing::{ListingId, Listings};
use cmdr_visits::{VisitStore, VisitStoreError};
use serde::{Deserialize, Serialize};

use super::GoToPathResolution;
use super::history::RecentPathEntry;
use crate::about::place::{Mounts, is_gone};
use crate::volume_registry::app_path_routes_over_its_parent;

/// How long the first answer waits for the visits: they're a few small files on the boot disk,
/// so this only runs out while a save holds a busy disk, or older visits still move over.
const VISITS_BUDGET: Duration = Duration::from_millis(100);

/// How long an answer asked to `wait` does: past the store's own 30 s cap on that move.
const PATIENT_VISITS_BUDGET: Duration = Duration::from_secs(35);

/// How long one answer looks for folders that are gone, all of them together. A folder nobody
/// got to stays in the list, as one on another drive does.
const GONE_BUDGET: Duration = Duration::from_millis(50);

/// What a typed name offers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct FoundPlaces {
    /// Best first.
    pub rows: Vec<FoundPlace>,
    /// Whether more matched than `rows` holds.
    pub more: bool,
    /// Whether the visited folders are missing because they couldn't be read in time, so
    /// "nothing matches" isn't known yet.
    pub visits_pending: bool,
}

/// A registered drive: where it's mounted, and whether it answers now.
#[derive(Debug, Clone)]
struct Drive {
    id: VolumeId,
    root: AppPathBuf,
    connected: bool,
    /// Whether its rows are servers and shares, which are no folders to go to by their path.
    lists_shares: bool,
}

/// A server or a phone, as the frontend's volume list names it: the one place that has every name.
#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PlaceName {
    /// Where its paths start, as an app path.
    pub root: String,
    /// What the app calls it.
    pub name: String,
}

/// The rows a pane shows: its listing, and its hidden-files setting.
#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PaneRows {
    /// The pane's listing.
    pub listing_id: String,
    /// The drive it's on.
    pub volume_id: String,
    /// Whether the pane shows hidden files.
    pub include_hidden: bool,
}

/// The registry's rows, as [`find`] and [`forget_visits`] take them.
type Volumes = Vec<(VolumeId, Arc<dyn Volume>)>;

/// Every drive of `volumes` that isn't a view into another one, from memory: no syscall, no dial.
fn drives(volumes: Volumes) -> Vec<Drive> {
    volumes
        .into_iter()
        .filter(|(_, volume)| !volume.routes_over_a_parent())
        .map(|(id, volume)| Drive {
            id,
            root: volume.root().to_owned(),
            connected: volume.connection_state().is_none_or(|state| state.is_live()),
            lists_shares: volume.backend_kind() == BackendKind::ShareList,
        })
        .collect()
}

/// One typed name, as the dialog asks about it.
pub struct Asked {
    /// The text in the box.
    pub input: String,
    /// The focused pane's folder.
    pub base_dir: String,
    /// What [`super::resolve`] said about the same text, if the dialog has heard.
    pub named_here: Option<GoToPathResolution>,
    /// The focused pane's rows, once it has some.
    pub pane: Option<PaneRows>,
    /// The names of the servers and phones.
    pub places: Vec<PlaceName>,
    /// The dialog's recents, newest first.
    pub recents: Vec<RecentPathEntry>,
}

/// What `asked` offers, over the app's visit store, its registered `volumes`, and its panes' `listings`. `wait` asks
/// for the visits however long they take.
pub async fn find(
    store: Option<Arc<VisitStore>>,
    volumes: Volumes,
    listings: Listings,
    asked: Asked,
    wait: bool,
) -> FoundPlaces {
    let budget = if wait { PATIENT_VISITS_BUDGET } else { VISITS_BUDGET };
    find_over(store, drives(volumes), listings, budget, asked).await
}

async fn find_over(
    store: Option<Arc<VisitStore>>,
    drives: Vec<Drive>,
    listings: Listings,
    visits_budget: Duration,
    asked: Asked,
) -> FoundPlaces {
    let read_from = drives.clone();
    let read = async move {
        let visits = tokio::task::spawn_blocking(move || match store {
            Some(store) => visited_folders(&store, &read_from),
            None => Vec::new(),
        });
        visits.await.map_err(|_| ())
    };
    let visited = timeout_detached_typed(visits_budget, || (), |_| (), read).await;
    let visits_pending = visited.is_err();
    let visited = visited.unwrap_or_default();

    let ranked = tokio::task::spawn_blocking(move || rank_over(asked, &drives, &listings, &visited))
        .await
        .unwrap_or_else(|e| {
            log::warn!(target: "go_to_path", "ranking folders by name panicked: {e}");
            Ranked::default()
        });
    FoundPlaces {
        rows: ranked.rows,
        more: ranked.more,
        visits_pending,
    }
}

fn rank_over(asked: Asked, drives: &[Drive], listings: &Listings, visited: &[Visited]) -> Ranked {
    let parse = |text: &str| AppPathBuf::from_wire(text).ok();
    // A list of search results is no folder to go to.
    let here = super::pane_folder(&asked.base_dir)
        .filter(|path| path.kind() != PathKind::Scheme || drives.iter().any(|drive| path.is_on_volume(&drive.root)));
    let home = cmdr_fs::tilde::home_folder().as_deref().and_then(parse);
    // One that's no app path ends the list: skipping it would shift every number after it.
    let recent = |entry: &RecentPathEntry| {
        let is_file = entry.is_file;
        parse(&entry.path).map(|path| Recent { path, is_file })
    };
    let recents: Vec<Recent> = asked.recents.iter().map_while(recent).collect();
    let named_here = asked.named_here.and_then(as_named_here);
    let named = |place: PlaceName| {
        let root = parse(&place.root)?;
        Some(NamedPlace { root, name: place.name })
    };
    let places: Vec<NamedPlace> = asked.places.into_iter().filter_map(named).collect();
    let known = Known {
        here: here.as_deref(),
        home: home.as_deref(),
        places: &places,
        named_here: named_here.as_ref(),
        recents: &recents,
        visited,
        now_secs: now_secs(),
        ..Known::default()
    };
    let on_screen = asked
        .pane
        .map(|pane| folders_on_screen(listings, &pane, &asked.input, &known, drives))
        .unwrap_or_default();
    let known = Known {
        on_screen: &on_screen,
        ..known
    };
    // Read once, and only when a visited folder matches.
    let boot_disk = LazyCell::new(Mounts::of_the_boot_disk);
    let look = |path: &AppPath| {
        let elsewhere = drives
            .iter()
            .any(|drive| drive.id.as_str() != DEFAULT_VOLUME_ID && path.is_on_volume(&drive.root));
        !elsewhere && boot_disk.as_ref().is_some_and(|mounts| is_gone(&path.wire(), mounts))
    };
    rank(&asked.input, &known, while_time_lasts(GONE_BUDGET, look))
}

/// The folders `pane` shows that `text` matches. From the rows it has in memory: ❌ never a listing,
/// and nothing is asked of its drive.
///
/// Left out: what going by its path doesn't reach. That's a server's list of shares, and anything
/// inside a `.git` view, a snapshot, or an archive.
fn folders_on_screen(
    listings: &Listings,
    pane: &PaneRows,
    text: &str,
    known: &Known<'_>,
    drives: &[Drive],
) -> Vec<AppPathBuf> {
    let Some(drive) = drives.iter().find(|drive| drive.id.as_str() == pane.volume_id) else {
        return Vec::new();
    };
    if drive.lists_shares {
        return Vec::new();
    }
    let goes_to = |path: &AppPath| {
        if app_path_routes_over_its_parent(path) {
            return None;
        }
        // ❗ A phone's rows over MTP count from its storage: `/DCIM` there is no folder of this computer.
        if drive.root.kind() == PathKind::Scheme && path.kind() != PathKind::Scheme {
            return drive.root.join_relative(&*path.strip_volume_prefix(path.root())?).ok();
        }
        Some(path.to_owned())
    };
    let id = ListingId::from_wire(pane.listing_id.as_str());
    let found = listings.with_rows(&id, pane.include_hidden, |rows| {
        let folders = rows.iter().filter(|entry| entry.is_directory);
        let named = folders.map(|entry| (entry.name.shown(), &*entry.path));
        matching_on_screen(text, named, known, goes_to)
    });
    // The pane has moved on, and its next listing isn't in yet.
    found.unwrap_or_default()
}

/// `look`, and "not gone" without looking once `budget` has run out, from the first look on.
fn while_time_lasts(budget: Duration, look: impl Fn(&AppPath) -> bool) -> impl FnMut(&AppPath) -> bool {
    let mut started = None;
    move |path| {
        let started = *started.get_or_insert_with(Instant::now);
        started.elapsed() < budget && look(path)
    }
}

/// Forgets every visit to the folder at the app path `path`, on each of `volumes` that holds it:
/// a cloud drive's folder can have been visited as the boot disk's too. Blocking.
///
/// ❗ Only for the person's own click on a row's ×.
pub fn forget_visits(store: &VisitStore, volumes: Volumes, path: &str) -> Result<(), VisitStoreError> {
    forget_visits_in(store, &drives(volumes), path)
}

fn forget_visits_in(store: &VisitStore, drives: &[Drive], path: &str) -> Result<(), VisitStoreError> {
    let mut outcome = Ok(());
    for drive in drives {
        if let Some(stored) = to_store_path(path, &drive.root.wire()) {
            outcome = outcome.and(store.forget_folder(&drive.id, &stored));
        }
    }
    outcome
}

/// The visited folders of every connected drive, as app paths. Blocking.
fn visited_folders(store: &VisitStore, drives: &[Drive]) -> Vec<Visited> {
    let mut found = Vec::new();
    for drive in drives.iter().filter(|drive| drive.connected) {
        for (stored, (count, last_secs)) in store.visits(&drive.id) {
            let path = from_store_path(&stored, &drive.root.wire());
            if let Some(path) = path.and_then(|path| AppPathBuf::from_wire(&path).ok()) {
                found.push(Visited { path, count, last_secs });
            }
        }
    }
    found
}

fn as_named_here(resolution: GoToPathResolution) -> Option<NamedHere> {
    let (path, kind) = match resolution {
        GoToPathResolution::Directory { path, .. } => (path, PlaceKind::Folder),
        GoToPathResolution::File { path, .. } => (path, PlaceKind::File),
        GoToPathResolution::NearestAncestor { .. } | GoToPathResolution::Invalid { .. } => return None,
    };
    Some(NamedHere {
        path: AppPathBuf::from_wire(&path).ok()?,
        kind,
    })
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

#[cfg(test)]
#[path = "by_name_tests.rs"]
mod tests;
