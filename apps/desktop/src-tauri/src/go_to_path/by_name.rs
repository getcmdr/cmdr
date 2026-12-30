//! "Go to folder" by name: what the app hands the ranking (`cmdr_fs::go_to_name`), and what a
//! row's × does. The order itself is decided there.
//!
//! ❗ **A keystroke must never wake a drive.** Whether a visited folder is still there is looked
//! up on the boot disk alone ([`BootDisk`]); on any other drive or share it stays in the list,
//! and going there says what's true.
//!
//! ❗ **Nor may it wait for one.** Reading the visits gets [`VISITS_BUDGET`]; past that the
//! answer comes without them and says so, and the dialog asks again with `wait`.

use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use cmdr_agent_tools::place::{from_store_path, to_store_path};
use cmdr_fs::app_path::{AppPath, AppPathBuf, PathKind};
use cmdr_fs::deadline::timeout_detached_typed;
use cmdr_fs::go_to_name::{FoundPlace, Known, NamedHere, PlaceKind, Ranked, Visited, rank};
use cmdr_fs::name_fold::{Folding, strip_folded};
use cmdr_fs::volume::{DEFAULT_VOLUME_ID, VolumeId};
use cmdr_visits::{VisitStore, VisitStoreError};
use serde::Serialize;

use super::GoToPathResolution;

/// How long the first answer waits for the visits: they're a few small files on the boot disk,
/// so this only runs out while a save holds a busy disk, or older visits still move over.
const VISITS_BUDGET: Duration = Duration::from_millis(100);

/// How long an answer asked to `wait` does: past the store's own 30 s cap on that move.
const PATIENT_VISITS_BUDGET: Duration = Duration::from_secs(35);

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
}

/// Every registered drive that isn't a view into another one, from memory: no syscall, no dial.
fn drives() -> Vec<Drive> {
    crate::volume_registry::get_volume_manager()
        .list_volumes_with_handles()
        .into_iter()
        .filter(|(_, volume)| !volume.routes_over_a_parent())
        .map(|(id, volume)| Drive {
            id,
            root: volume.root().to_owned(),
            connected: volume.connection_state().is_none_or(|state| state.is_live()),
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
    /// The dialog's recents, newest first.
    pub recents: Vec<String>,
}

/// What `asked` offers. `wait` asks for the visits however long they take.
pub async fn find(asked: Asked, wait: bool) -> FoundPlaces {
    let budget = if wait { PATIENT_VISITS_BUDGET } else { VISITS_BUDGET };
    find_over(crate::visits_host::visits().cloned(), drives(), budget, asked).await
}

async fn find_over(
    store: Option<Arc<VisitStore>>,
    drives: Vec<Drive>,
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

    let ranked = tokio::task::spawn_blocking(move || rank_over(asked, &drives, &visited))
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

fn rank_over(asked: Asked, drives: &[Drive], visited: &[Visited]) -> Ranked {
    let parse = |text: &str| AppPathBuf::from_wire(text).ok();
    // A list of search results is no folder to go to.
    let here = super::pane_folder(&asked.base_dir)
        .filter(|path| path.kind() != PathKind::Scheme || drives.iter().any(|drive| path.is_on_volume(&drive.root)));
    let home = cmdr_fs::tilde::home_folder().as_deref().and_then(parse);
    // One that's no app path ends the list: skipping it would shift every number after it.
    let recents: Vec<AppPathBuf> = asked.recents.iter().map_while(|path| parse(path)).collect();
    let named_here = asked.named_here.and_then(as_named_here);
    let mut boot_disk = None;
    let known = Known {
        here: here.as_deref(),
        home: home.as_deref(),
        named_here: named_here.as_ref(),
        recents: &recents,
        visited,
        now_secs: now_secs(),
    };
    rank(&asked.input, &known, |path| {
        boot_disk.get_or_insert_with(|| BootDisk::of(drives)).has_lost(path)
    })
}

/// Forgets every visit to the folder at the app path `path`, on each registered drive that
/// holds it: a cloud drive's folder can have been visited as the boot disk's too. Blocking.
///
/// ❗ Only for the person's own click on a row's ×.
pub fn forget_visits(path: &str) -> Result<(), VisitStoreError> {
    match crate::visits_host::visits() {
        Some(store) => forget_visits_in(store, &drives(), path),
        None => Ok(()),
    }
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

/// The one disk a keystroke may look at, and where on it other disks start.
struct BootDisk {
    /// Every other registered drive's root and every mount point, or `None` when the mount
    /// table can't be read, and nothing is looked at.
    elsewhere: Option<Vec<PathBuf>>,
}

impl BootDisk {
    fn of(drives: &[Drive]) -> Self {
        let boot = AppPathBuf::from_wire(&cmdr_fs::mount_layout::boot_volume_root())
            .ok()
            .and_then(|root| root.to_native_plain().ok());
        let others = drives.iter().filter(|drive| drive.id.as_str() != DEFAULT_VOLUME_ID);
        let elsewhere = cmdr_local::mounts::list().map(|mounts| {
            mounts
                .into_iter()
                .chain(others.filter_map(|drive| drive.root.to_native_plain().ok()))
                .filter(|root| Some(root) != boot.as_ref())
                .collect()
        });
        Self { elsewhere }
    }

    /// Whether `path` was on this disk and isn't there any more. `false` for anything it would
    /// take another disk to answer.
    ///
    /// Asked name by name from the root, without the OS following a link: one look at the whole
    /// path would follow a link in the middle of it, onto a share. A link is read, and its
    /// target asked about only when that's on this disk too.
    fn has_lost(&self, path: &AppPath) -> bool {
        let Ok(mut native) = path.to_native_plain() else {
            return false;
        };
        for _ in 0..=MAX_LINKS {
            if !self.holds(&native) {
                return false;
            }
            match look(&native) {
                Look::Lost => return true,
                Look::ThereOrUnknown => return false,
                Look::LeadsTo(target) => native = target,
            }
        }
        false
    }

    fn holds(&self, path: &Path) -> bool {
        self.elsewhere.as_ref().is_some_and(|elsewhere| {
            !elsewhere
                .iter()
                .any(|root| strip_folded(path, root, Folding::Folded).is_some())
        })
    }
}

/// How many links on the way to a folder are read before giving up on it, as the OS does.
const MAX_LINKS: usize = 32;

/// What one walk down a path found.
enum Look {
    Lost,
    ThereOrUnknown,
    /// A link on the way: where the path leads, not looked at.
    LeadsTo(PathBuf),
}

fn look(path: &Path) -> Look {
    let from_the_root: Vec<&Path> = path.ancestors().collect();
    for step in from_the_root.into_iter().rev() {
        match std::fs::symlink_metadata(step) {
            Ok(found) if found.is_symlink() => {
                return match std::fs::read_link(step) {
                    Ok(target) => through_link(step, &target, path).map_or(Look::ThereOrUnknown, Look::LeadsTo),
                    Err(_) => Look::ThereOrUnknown,
                };
            }
            Ok(found) if found.is_dir() => {}
            Ok(_) => return Look::Lost,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Look::Lost,
            Err(_) => return Look::ThereOrUnknown,
        }
    }
    Look::ThereOrUnknown
}

/// `path` with its leading `link` replaced by where that leads. `None` for a target with a `..`
/// after a name: only the disk knows what that means.
fn through_link(link: &Path, target: &Path, path: &Path) -> Option<PathBuf> {
    let mut led = link.parent()?.to_path_buf();
    let mut named = false;
    for part in target.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir if named => return None,
            Component::ParentDir => {
                led.pop();
            }
            // An absolute target's root replaces everything before it.
            part => {
                named = matches!(part, Component::Normal(_));
                led.push(part);
            }
        }
    }
    led.extend(path.strip_prefix(link).ok()?.components());
    Some(led)
}

#[cfg(test)]
#[path = "by_name_tests.rs"]
mod tests;
