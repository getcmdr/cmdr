//! Whether an index that calls itself fresh may still have missed changes on the ground a read
//! asks about, and the one sentence every read says so with.
//!
//! When the OS drops change events, it names a folder to look through again. Cmdr rescans a deep
//! one within minutes and a near-root one at most once a day, and the drive's badge stays green
//! meanwhile, on purpose (`crates/cmdr-index/src/indexing/reconcile/reconciler/rescan/DETAILS.md`). A person
//! sees the folder they're in re-read; an agent acts on rows alone, so its reads say it.

use cmdr_fs::firmlinks::normalize_path;
use cmdr_fs::name_fold::fold_name;
use cmdr_index::{Freshness, IndexStatusResponse};
use serde::Serialize;

use crate::host::IndexVolumeFact;

/// Why a fresh index may be wrong about some ground.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum MissedChanges {
    /// The OS lost track of changes somewhere on the volume, and the next full scan is what
    /// catches up.
    SignalsLost,
    /// A rescan that touches the ground is queued or running.
    RescanDue,
}

impl MissedChanges {
    /// What a model reads: why the answer may be off, and how to be sure about one item.
    pub(crate) fn note(self) -> &'static str {
        match self {
            Self::SignalsLost => {
                "The system dropped some file change events since the last full scan, so this may show items that are gone or miss new ones. Check an item with about_item before acting on it."
            }
            Self::RescanDue => {
                "Cmdr hasn't rescanned all of this since the system reported changes here, so this may show items that are gone or miss new ones. Check an item with about_item before acting on it."
            }
        }
    }
}

impl IndexVolumeFact {
    /// Whether the index may have missed changes on `ground`: app paths, or the whole volume for
    /// `None`. A queued rescan counts at, under, and above each path, since a folder's total holds
    /// what's under it. The volume-wide reason outranks it: it lasts longer.
    pub(crate) fn missed_on(&self, ground: Option<&[String]>) -> Option<MissedChanges> {
        if self.signals_lost {
            return Some(MissedChanges::SignalsLost);
        }
        let touched = match ground {
            None => !self.rescans_due.is_empty(),
            Some(_) if self.rescans_due.is_empty() => false,
            // Folded, because the index finds a folder in any case and either Unicode form where the
            // OS does. A twin that differs only in case is doubted along with it.
            Some(paths) => {
                let due: Vec<String> = self.rescans_due.iter().map(|due| fold_name(due).into_owned()).collect();
                paths
                    .iter()
                    .any(|path| IndexStatusResponse::walk_affects(&due, &fold_name(&normalize_path(path))))
            }
        };
        touched.then_some(MissedChanges::RescanDue)
    }

    /// Whether the index can vouch for `ground` right now: it's fresh, and missed nothing there.
    pub fn vouches_for(&self, ground: Option<&[String]>) -> bool {
        self.freshness.is_some_and(Freshness::is_authoritative) && self.missed_on(ground).is_none()
    }
}

#[cfg(test)]
#[path = "missed_tests.rs"]
pub(super) mod tests;
