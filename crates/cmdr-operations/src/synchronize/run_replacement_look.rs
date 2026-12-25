//! The look at a replaced entry right before it's set aside: whether it still holds what the person
//! reviewed, and nothing else. Nothing is touched here.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use cmdr_fs::app_path::{AppPath, AppPathBuf, PathArithmetic};
use cmdr_fs::entry::FileEntry;
use cmdr_fs::rt::Runtime;
use cmdr_fs::volume::{EntryKind, Volume, VolumeError};
use cmdr_operation_log::types::SkipReason;

use super::super::super::super::delete::first_locked_path;
use super::super::super::super::share_links::is_given_away;
use super::super::super::super::target_binding::TargetExpectation;
use super::super::super::super::transfer::volume::{PathRole, PathedVolumeError, failed_path_text};
use super::super::super::super::transfer::volume_outage::through_outages;
use super::super::super::super::types::WriteOperationError;
use super::{Ending, Replacement, Runner, ended_by};

/// What a look at the old entry found.
pub(super) enum Look {
    /// It's what the person reviewed.
    AsReviewed {
        is_directory: bool,
    },
    /// Nothing is there any more.
    Gone,
    Differs(Differences),
}

/// Why the old entry isn't what the person reviewed.
// DEFAULT-OK: nothing found yet that says so.
#[derive(Default)]
pub(super) struct Differences {
    /// The reason for each item that has one of its own.
    pub(super) reasons: HashMap<AppPathBuf, SkipReason>,
    /// The items no path can be trusted to reach (`../out_of_reach.rs`).
    pub(super) unreached: HashSet<AppPathBuf>,
}

impl Runner {
    /// Whether the old entry holds what the person reviewed and nothing else, by listing it whole.
    /// `Err` ends the run: a cancel, or a side that's out. Nothing was touched.
    pub(super) async fn look_again(&self, unit: &Replacement) -> Result<Look, Ending> {
        let volume = Arc::clone(self.volume(unit.side));
        let root = match TargetExpectation::read(&*volume, &unit.place).await {
            Ok(TargetExpectation::Absent) => return Ok(Look::Gone),
            Ok(root) => root,
            Err(_) => return Ok(differs(&unit.place, SkipReason::UnverifiablePrecondition)),
        };
        let runtime = self.state.scope().host().runtime();
        // Set aside through its mount, what the link leads to would go.
        if is_given_away(&runtime, &*volume, &unit.place).await {
            return Ok(differs(&unit.place, SkipReason::UnverifiablePrecondition));
        }
        let is_directory = root == TargetExpectation::Directory;
        // A lookup of one of these may open the file beside it, so nothing here may go by its path.
        let mut unreached: HashSet<AppPathBuf> = (unit.deletes.iter())
            .filter(|item| item.shares_its_name)
            .map(|item| item.path.clone())
            .collect();
        let mut found = HashMap::from([(unit.place.clone(), root)]);
        let mut waiting = if is_directory {
            vec![unit.place.clone()]
        } else {
            Vec::new()
        };
        while let Some(folder) = waiting.pop() {
            if self.state.stop_or_park_async().await {
                return Err(Ending::Cancelled);
            }
            let listed = through_outages(&self.state, &[&volume], || async {
                let listed = list_a_real_folder(&runtime, &*volume, &folder).await;
                listed.map_err(|e| PathedVolumeError::new(PathRole::Destination, &folder, e))
            })
            .await;
            let entries = match listed {
                Ok(Some(entries)) => entries,
                // What it leads to was never this entry's to replace, whatever the review listed.
                Ok(None) => return Ok(differs(&folder, SkipReason::TargetChanged)),
                Err(failure) if failure.error.transport_fault().is_some() => return Err(ended_by(failure)),
                Err(failure) if matches!(failure.error, VolumeError::Cancelled(_)) => return Err(Ending::Cancelled),
                Err(_) => return Ok(differs(&folder, SkipReason::UnverifiablePrecondition)),
            };
            for entry in entries {
                let live = TargetExpectation::of_entry(&entry);
                let path = entry.path.as_app_path().to_owned();
                if live == TargetExpectation::Directory {
                    waiting.push(path.clone());
                }
                if found.contains_key(&path) || is_out_of_reach(&*volume, &path).await {
                    unreached.insert(path.clone());
                }
                // It would go with the rest of the entry, and through the mount what it leads to instead.
                if live != TargetExpectation::Directory && is_given_away(&runtime, &*volume, &path).await {
                    return Ok(differs(&path, SkipReason::UnverifiablePrecondition));
                }
                found.insert(path, live);
            }
        }
        if !unreached.is_empty() {
            return Ok(Look::Differs(Differences {
                unreached,
                ..Differences::default()
            }));
        }
        let entries = found.len();
        let mut reasons = HashMap::new();
        let mut reviewed = 0;
        for item in &unit.deletes {
            // A listing may spell a name its own way, so one it doesn't name is asked about.
            let live = match found.remove(&item.path) {
                Some(live) => live,
                None => match TargetExpectation::read(&*volume, &item.path).await {
                    Ok(live) => live,
                    Err(_) => {
                        reasons.insert(item.path.clone(), SkipReason::UnverifiablePrecondition);
                        continue;
                    }
                },
            };
            if live == TargetExpectation::Absent {
                continue;
            }
            reviewed += 1;
            if !item.target.is_met_by(&live) {
                reasons.insert(item.path.clone(), SkipReason::TargetChanged);
            }
        }
        // More in there than the person reviewed: the folders holding it say so.
        if reviewed < entries {
            for unknown in found.keys() {
                if let Some(folder) = unknown.parent() {
                    reasons.entry(folder.to_owned()).or_insert(SkipReason::DirNotEmpty);
                }
            }
        }
        if !reasons.is_empty() || reviewed < entries {
            return Ok(Look::Differs(Differences {
                reasons,
                ..Differences::default()
            }));
        }
        // A lock the delete would go straight through on Windows stops the run here, as it stops
        // a plain delete there.
        let files = unit.deletes.iter().filter(|d| !d.is_folder()).map(|d| d.path.clone());
        if let Some(locked) = first_locked_path(&volume, &self.state, files).await {
            return Err(Ending::Failed(WriteOperationError::FileLocked {
                path: failed_path_text(&locked),
            }));
        }
        Ok(Look::AsReviewed { is_directory })
    }
}

/// What `folder` holds, or `None` when it's a link that `volume`'s listings call a folder
/// (`crate::share_links`): asked right before the listing, which would go through it.
async fn list_a_real_folder(
    runtime: &Runtime,
    volume: &dyn Volume,
    folder: &AppPath,
) -> Result<Option<Vec<FileEntry>>, VolumeError> {
    if is_given_away(runtime, volume, folder).await {
        return Ok(None);
    }
    if !volume.backend_kind().listings_mark_links() && volume.entry_kind(folder).await? != EntryKind::Directory {
        return Ok(None);
    }
    volume.list_directory(folder, None).await.map(Some)
}

fn differs(at: &AppPath, why: SkipReason) -> Look {
    Look::Differs(Differences {
        reasons: HashMap::from([(at.to_owned(), why)]),
        ..Differences::default()
    })
}

/// Whether the item its folder just listed at `path` is one a lookup of that path doesn't find: a
/// mounted share that shows a server's name in another form than it takes (`../twin_names.rs`).
/// Costs nothing for an ASCII name, or for a volume that finds names by their own bytes.
async fn is_out_of_reach(volume: &dyn Volume, path: &AppPath) -> bool {
    volume.local_path().is_some()
        && path.file_name().is_some_and(|name| !name.wire().is_ascii())
        && matches!(
            TargetExpectation::read(volume, path).await,
            Ok(TargetExpectation::Absent)
        )
}
