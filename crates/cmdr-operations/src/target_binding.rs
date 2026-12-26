//! What a reviewed batch expects to find at each place it lands an item, and the
//! check that holds the destination to it right before a destructive act.
//!
//! The target twin of `source_binding.rs`. A synchronize run is decided against
//! both trees as they looked when the person confirmed it, and runs later, item by
//! item. In between, the file it would overwrite can be edited, or something can
//! appear where the plan saw nothing. Overwriting either is acting on a file
//! nobody reviewed, so the cross-volume conflict resolver asks this binding at
//! the one moment that matters: a clash, right before its resolution writes.
//!
//! **Nothing here asks who started the operation.** An operation with no
//! [`ExpectedTargets`] is never checked, so every user-started copy resolves its
//! clashes exactly as it always did. The binding is an input, ❌ never a policy.
//!
//! **Binding is all-or-nothing, as for sources.** A landing this doesn't name is
//! unverifiable and its clash skips; an `Absent` expectation skips ANY clash,
//! whatever the configured policy says, because "there was nothing there" is the
//! only thing the person agreed to write over. DETAILS § "Binding the targets".

use std::collections::HashMap;
use std::sync::Mutex;

use cmdr_fs::app_path::{AppPath, AppPathBuf, PathArithmetic};
use cmdr_fs::entry::FileEntry;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::volume::{EntryKind, Volume, VolumeError};
use cmdr_operation_log::types::SkipReason;

use super::source_binding::SourceUnread;
use super::types::ConflictResolution;

/// What a caller expects to find at one landing: nothing, a file as it was, or a
/// folder.
///
/// Read through the volume (`FileEntry`), so a local disk and a share answer in
/// the same units: bytes, and whole Unix seconds for the modification time, the
/// units a listing gives the plan that captured it. A field the expectation
/// leaves `None` isn't compared (MTP reports no time); one it names and the live
/// entry can't answer is a mismatch, ❌ never a match.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TargetExpectation {
    /// Nothing is there.
    Absent,
    /// A file (or a link, which is a leaf), as it looked.
    File {
        /// Its size in bytes, when known.
        size: Option<u64>,
        /// Its modification time in Unix seconds, when known.
        modified: Option<i64>,
    },
    /// A real folder. Like `SourceFingerprint`'s, its own size and time move
    /// with every child write, so "still a folder" is the whole expectation.
    Directory,
}

impl TargetExpectation {
    /// What is at `path` on `volume` now.
    ///
    /// # Errors
    ///
    /// [`SourceUnread::Unreadable`] when the stat didn't answer. A `NotFound` is
    /// an answer: [`Self::Absent`].
    pub async fn read(volume: &dyn Volume, path: &AppPath) -> Result<Self, SourceUnread> {
        match volume.get_metadata(path).await {
            Ok(entry) => Ok(Self::of_entry(&entry)),
            Err(VolumeError::NotFound(_)) => Ok(Self::Absent),
            Err(_) => Err(SourceUnread::Unreadable),
        }
    }

    /// [`Self::read`] for a landing something is about to be copied to: a name the volume can't
    /// hold reads as [`Self::Absent`], since nothing can be there under it. The copy then runs
    /// into the name itself and asks the person about it (`refused_name.rs`).
    ///
    /// ❌ Never for an item to delete, where absent means "already gone, all done".
    ///
    /// # Errors
    ///
    /// As [`Self::read`].
    pub(crate) async fn read_landing(volume: &dyn Volume, path: &AppPath) -> Result<Self, SourceUnread> {
        match volume.get_metadata(path).await {
            Ok(entry) => Ok(Self::of_entry(&entry)),
            Err(VolumeError::NotFound(_) | VolumeError::InvalidName(_)) => Ok(Self::Absent),
            Err(_) => Err(SourceUnread::Unreadable),
        }
    }

    /// What a listed or stat'ed entry describes.
    pub fn of_entry(entry: &FileEntry) -> Self {
        match EntryKind::of(entry) {
            EntryKind::Directory => Self::Directory,
            EntryKind::File | EntryKind::Symlink => Self::File {
                size: entry.size,
                modified: entry.modified_at.and_then(|secs| i64::try_from(secs).ok()),
            },
        }
    }

    /// Whether `live` is what this expectation describes.
    pub fn is_met_by(&self, live: &Self) -> bool {
        match (self, live) {
            (Self::Absent, Self::Absent) | (Self::Directory, Self::Directory) => true,
            (
                Self::File { size, modified },
                Self::File {
                    size: live_size,
                    modified: live_modified,
                },
            ) => {
                field_holds(size.as_ref(), live_size.as_ref()) && field_holds(modified.as_ref(), live_modified.as_ref())
            }
            _ => false,
        }
    }
}

/// A field the expectation names must be the live one; a field it leaves out
/// isn't compared.
fn field_holds<T: PartialEq>(expected: Option<&T>, live: Option<&T>) -> bool {
    expected.is_none_or(|expected| live == Some(expected))
}

/// The landings one operation may write over, and what each held when its
/// caller last looked, keyed by the landing as its volume spells it.
///
/// It also keeps the reason each clash it turned into a Skip was skipped, so the
/// operation that owns it can report that reason on the item's
/// `source_item_done` ([`Self::skip_reason_for`]).
#[derive(Debug)]
pub(crate) struct ExpectedTargets {
    by_landing: HashMap<AppPathBuf, TargetExpectation>,
    skipped: Mutex<HashMap<AppPathBuf, SkipReason>>,
}

impl ExpectedTargets {
    /// A binding of each landing to what was there at review time.
    pub(crate) fn new(entries: impl IntoIterator<Item = (AppPathBuf, TargetExpectation)>) -> Self {
        Self {
            by_landing: entries.into_iter().collect(),
            skipped: Mutex::new(HashMap::new()),
        }
    }

    /// The reason a clash at `landing` was skipped by this binding, if it was.
    pub(crate) fn skip_reason_for(&self, landing: &AppPath) -> Option<SkipReason> {
        self.skipped.lock_ignore_poison().get(landing).copied()
    }

    /// Whether `landing` is inside one that the review saw empty.
    fn lands_in_a_new_folder(&self, landing: &AppPath) -> bool {
        let absent = |above: &AppPath| matches!(self.by_landing.get(above), Some(TargetExpectation::Absent));
        std::iter::successors(landing.parent(), |above| above.parent()).any(absent)
    }

    /// The cross-volume resolver's gate: the resolution a clash at `landing`
    /// takes once the binding has had its say. Reads the live entry through
    /// `volume` only when the expectation is one a live entry can meet.
    ///
    /// The one rule: a clash is, by definition, something AT the landing, so
    /// `Absent` never holds, and neither does a landing the binding doesn't
    /// name or a live entry that can't be read.
    pub(crate) async fn gate_on(
        &self,
        volume: &dyn Volume,
        landing: &AppPath,
        resolution: ConflictResolution,
    ) -> ConflictResolution {
        let reason = match self.by_landing.get(landing) {
            // Inside a folder that wasn't there at the review, whatever has the name is new.
            None if self.lands_in_a_new_folder(landing) => SkipReason::TargetChanged,
            None => SkipReason::UnverifiablePrecondition,
            Some(TargetExpectation::Absent) => SkipReason::TargetChanged,
            Some(expected) => match TargetExpectation::read(volume, landing).await {
                Ok(live) if expected.is_met_by(&live) => return resolution,
                Ok(_) => SkipReason::TargetChanged,
                Err(_) => SkipReason::UnverifiablePrecondition,
            },
        };
        log::info!(
            target: "target_binding",
            "skipping the item bound for {}: the destination isn't what was reviewed ({reason:?})",
            LogPrivate::path(landing)
        );
        self.skipped.lock_ignore_poison().insert(landing.to_owned(), reason);
        ConflictResolution::Skip
    }
}

#[cfg(test)]
mod tests;
