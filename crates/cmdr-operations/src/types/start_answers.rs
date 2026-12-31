//! What an operation answers by itself, because nobody will be there to ask:
//! the start config of an agent's operation (#1993), and the per-item skip
//! list it settles with.

use serde::{Deserialize, Serialize};

use cmdr_fs::app_path::{AppPath, AppPathBuf};

use super::ConflictResolution;
use super::KnownSize;
use crate::host::Grounds;

/// The answers an operation starts with, so it never parks on a person.
///
/// With no window there's nobody to answer a clash prompt, a Locked question, or
/// "carry on without the sources that left?", so an agent's start carries every
/// answer up front. Each question gets one fixed answer except a clash's, which
/// the caller picks from the two that destroy nothing:
///
/// - **A clash**: [`ClashAnswer`]. ❌ No `Stop` and no Overwrite family: neither
///   is representable here, and the start holds the config's policy to this one
///   (`WriteOperationConfig::held_to_its_answers`).
/// - **A folder meeting a folder** (a move): skipped as the clash it is, in the skip list as
///   `conflict` with a `folder` destination, instead of merged (a merge ends the undo,
///   `DirectoryMerge`), when `skips_folder_merges` says so (the default). Holds on one
///   filesystem, one volume, or a staged cross-filesystem move; a person's move merges as it
///   always did.
/// - **Locked items** (a move): left where they are, each in the skip list as
///   `locked`. ❌ Never unlocked: that's a person's consent.
/// - **Sources that left while queued**: carried on without, each in the skip
///   list as `sourceGone`.
/// - **A name the destination refuses**: skipped, in the skip list as
///   `nameRefused`.
/// - **A space shortfall**: refused (`SpaceShortfall::Refuse`), before anything
///   is written.
/// - **A link** the walk can't land as a link (any move that copies, a source that can't read its
///   target, a destination that can't hold or proves it can't, a copy inside one volume) is left
///   out and counted as `link`, decided per entry from its own type: an agent's transfer never
///   dereferences one inside a tree.
/// - **Protected entries** inside a copied, moved, or compressed folder, where they sit or where
///   they'd land: left out and counted as `protected`, where the host answers the
///   `ProtectedEntries` seam. A move that renames can't leave one out, so it refuses
///   (`HoldsProtected`, `LandsProtected`). Only the ground a person agreed to
///   ([`StartAnswers::agreed`]) goes through, entry by entry; Cmdr's own data never does.
///
/// Rides the config beside it, ❌ never the wire: `#[serde(skip)]` on both
/// configs, so no dialog can send it. `None` there is a person's operation,
/// which asks exactly as it always did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartAnswers {
    /// What a name already taken at the destination gets.
    pub on_clash: ClashAnswer,
    /// The caller was told this operation is fully rollbackable
    /// (`Operations::plan_reversibility` said `FullyRollbackable`), so it must
    /// do nothing beyond undo: each act that would end the undo is refused BEFORE
    /// it's made. A clash a staged cross-filesystem move meets while landing is
    /// left alone (its source stays, and the rows already journaled for it are
    /// taken back); a swap over an original and an in-place archive edit stop the
    /// operation with a taken-name refusal. What already ran stays journaled and
    /// rollbackable. Without it, an operation does what a person's would (bar
    /// a clash, which it skips or keeps both, and a folder merge, per `skips_folder_merges`) and
    /// says in its journal what it couldn't undo.
    pub requires_rollbackable: bool,
    /// Exactly the protected ground a person agreed to, place by place and kind by kind, as the
    /// question showed it. Every protected landing (and every protected entry a rename would
    /// carry) is checked against it: one it doesn't cover is left out, or refuses a rename, as if
    /// nobody had agreed. Empty for a start nobody was asked about. Cmdr's own data is never
    /// covered.
    pub agreed: AgreedGround,
    /// A folder meeting a same-named folder on a move is skipped as the clash it is, instead of
    /// merged (a merge ends the undo, `DirectoryMerge`). Explicit, ❌ never inferred from the
    /// answers existing: a windowless operation that isn't an agent's (a CLI, a scheduled job)
    /// merges as a person's move does, and says `false` here.
    pub skips_folder_merges: bool,
    /// The most bytes this operation may read from its sources in all, counted on the stream as
    /// it is read, so a source that declares no length (a bare `.gz`) can't outrun it. A file
    /// that passes it fails with `StorageFull` and lands nothing; later files fail the same way.
    /// `None` for a person's operation and for any agent start that sets no limit.
    pub byte_budget: Option<u64>,
}

/// A running byte count shared by every read of one operation, and the cap it may not pass.
#[derive(Debug, Clone)]
pub(crate) struct ByteBudget {
    most: u64,
    spent: std::sync::Arc<std::sync::atomic::AtomicU64>,
}

impl ByteBudget {
    /// A budget of `most` bytes, none spent.
    pub(crate) fn of(most: u64) -> Self {
        Self {
            most,
            spent: std::sync::Arc::default(),
        }
    }

    /// Counts `bytes` more as read. `false` once the total passes the cap.
    pub(crate) fn spend(&self, bytes: u64) -> bool {
        let total = self
            .spent
            .fetch_add(bytes, std::sync::atomic::Ordering::AcqRel)
            .saturating_add(bytes);
        total <= self.most
    }

    /// The cap.
    pub(crate) fn most(&self) -> u64 {
        self.most
    }
}

impl StartAnswers {
    /// Answers that skip every clash, promise nothing about undo, and carry
    /// nothing protected.
    #[must_use]
    pub const fn skipping_clashes() -> Self {
        Self {
            on_clash: ClashAnswer::Skip,
            requires_rollbackable: false,
            agreed: AgreedGround::nothing(),
            skips_folder_merges: true,
            byte_budget: None,
        }
    }
}

/// The protected ground a person agreed to an agent's transfer reaching, as the question named
/// it: each place with the kinds of ground at or under it. A place covers an entry at or under it
/// (by path components), for the kinds listed there. Cmdr's own data is never covered, whatever
/// is listed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgreedGround {
    /// Protected ground a move may carry along where it sits: a source above an anchored rule, or
    /// an entry the plan's walk found, in the source's spelling.
    pub carried: Vec<(AppPathBuf, Grounds)>,
    /// Protected or autostart ground a transfer may land in: an existing place a folder merges
    /// into, or an entry's landing the plan's walk found, in the destination's spelling.
    pub landing: Vec<(AppPathBuf, Grounds)>,
}

impl AgreedGround {
    /// Nothing agreed: every protected entry stays out, and every rename that would carry one
    /// refuses.
    #[must_use]
    pub const fn nothing() -> Self {
        Self {
            carried: Vec::new(),
            landing: Vec::new(),
        }
    }

    /// Whether a rename may carry the entry at `path`, protected as `grounds` where it sits.
    #[must_use]
    pub fn covers_carry(&self, path: &AppPath, grounds: Grounds) -> bool {
        covers(&self.carried, path, grounds)
    }

    /// Whether an entry may land at `path`, which is `grounds` ground.
    #[must_use]
    pub fn covers_landing(&self, path: &AppPath, grounds: Grounds) -> bool {
        covers(&self.landing, path, grounds)
    }

    /// Whether an entry an agent's copy or move would land at `landing`, which is `grounds`
    /// ground, stays out: protected ground nobody agreed to there, and Cmdr's own data always.
    /// `folder_existed` says whether the folder it lands in was there before the operation: a
    /// repository's hooks landing in a folder the move made (a fresh repo keeping its own) merge
    /// into nothing, so they're exempt; every other kind counts wherever it lands. The one rule,
    /// for the engine's walks and for the question that tells what they'll leave
    /// (`crate::left_behind`).
    pub(crate) fn keeps_out(&self, landing: &AppPath, grounds: Grounds, folder_existed: impl FnOnce() -> bool) -> bool {
        if grounds.cmdr_data {
            return true;
        }
        let counts = !grounds.merges_only_into_what_was_there() || folder_existed();
        grounds.any() && !self.covers_landing(landing, grounds) && counts
    }
}

fn covers(places: &[(AppPathBuf, Grounds)], path: &AppPath, grounds: Grounds) -> bool {
    if grounds.cmdr_data {
        return false;
    }
    let agreed = places
        .iter()
        .filter(|(place, _)| at_or_under(path, place))
        .fold(Grounds::NONE, |all, (_, kinds)| all.with(*kinds));
    grounds.within(agreed)
}

/// Whether `path` is `place` or sits under it, by whole components.
fn at_or_under(path: &AppPath, place: &AppPath) -> bool {
    let (path, place) = (path.wire(), place.wire());
    let place = place.trim_end_matches('/');
    *path == *place || path.strip_prefix(place).is_some_and(|rest| rest.starts_with('/'))
}

/// The two clash answers that destroy nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClashAnswer {
    /// Leave the item where it is; the one at the destination stays.
    Skip,
    /// Land the item under a free ` (1)` name beside the one already there
    /// (the engine's `Rename`).
    KeepBoth,
}

impl ClashAnswer {
    /// The engine policy this answer runs as.
    #[must_use]
    pub const fn policy(self) -> ConflictResolution {
        match self {
            Self::Skip => ConflictResolution::Skip,
            Self::KeepBoth => ConflictResolution::Rename,
        }
    }
}

/// How many skipped items a skip list names before it only counts.
pub(crate) const SKIP_LIST_CAP: usize = 100;

/// What an operation left out, item by item: the first [`SKIP_LIST_CAP`] with
/// their paths and why, and the count of every one.
///
/// Carried on `write-settled` for the transfers that keep one (copy, move,
/// compress), so an agent learns WHICH files stayed behind inside a folder, not
/// only how many (`files_skipped`). `None` there is an operation that keeps no
/// list, ❌ never "nothing skipped": that's `Some` with `total: 0`.
// DEFAULT-OK: the zero value is a list that hasn't met a skip yet, which is
// what every operation starts from.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SkippedItems {
    /// At most [`SKIP_LIST_CAP`] items, in the order the operation skipped them.
    pub items: Vec<SkippedItem>,
    /// Every item skipped, named above or not: `total - items.len()` were
    /// skipped past the cap.
    pub total: u64,
    /// How many of the operation's items it didn't do, whyever: left out, or never reached before
    /// it stopped (`Endings::not_done`). `None` where it doesn't know. For the host's record of how
    /// it ended: it doesn't cross the wire.
    #[serde(skip)]
    #[specta(skip)]
    pub not_done: Option<u64>,
    /// Links at the top of an archive that an agent's extract was never given: it follows none. In no count
    /// above. For the host's record too.
    #[serde(skip)]
    #[specta(skip)]
    pub archive_links_left_out: u64,
    /// Renames that swap names with each other, which a batch that runs as a move was never given. In no count
    /// above. For the host's record too.
    #[serde(skip)]
    #[specta(skip)]
    pub swaps_left_out: u64,
}

/// One item an operation left out, and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SkippedItem {
    /// The SOURCE item that stayed where it was, as the engine spells a path
    /// (`wire_paths::engine_text` for a native one, `failed_path_text` for a
    /// volume's).
    pub path: String,
    /// Why it stayed.
    pub reason: SkipCause,
    /// Whether it's a folder that stayed with everything in it. For the host's record, like
    /// `SkippedItems::not_done`.
    #[serde(skip)]
    #[specta(skip)]
    pub whole_folder: bool,
    /// How many files such a folder holds, where somebody counted. For the host's record too.
    #[serde(skip)]
    #[specta(skip)]
    pub files_inside: Option<u64>,
}

/// Why an operation left an item out. Typed, ❌ never a sentence: whoever reads
/// it words it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum SkipCause {
    /// Something already had its name at the destination, and the clash
    /// resolved to Skip.
    Conflict {
        /// What's at the destination under that name.
        destination: DestinationEntry,
        /// Its size: a file's exact length, a folder's from the drive index
        /// (maybe only a floor). `None` when nothing can vouch for one.
        destination_size: Option<KnownSize>,
    },
    /// The host's protected-entries check named it (credentials, Cmdr's own
    /// data), so a copy or compress left it out.
    Protected,
    /// An agent's transfer meets a link it would have to follow (a move across volumes, or a
    /// destination that can't hold links), and never dereferences one inside a tree: it stays
    /// where it is. Also a link whose target is gone, which any transfer that follows links
    /// leaves out.
    Link,
    /// It's a link to what stands at the destination, to something in there, or to a folder
    /// around it: an overwrite would have destroyed what it leads to (#2436).
    LinkToDestination,
    /// It's a link, and nobody could tell whether it leads to what stands at the destination, so
    /// an overwrite kept both.
    LinkUnverifiable,
    /// A move found it Locked and left it in place.
    Locked,
    /// It left its folder while the operation waited in the queue.
    SourceGone,
    /// The destination can't store its name (too long, reserved, a character
    /// it can't hold).
    NameRefused,
    /// Its folder lists it, and no path on this computer reaches it: another item there has the
    /// same listed name, or its own lookup finds nothing.
    OutOfReach,
    /// The destination folder lists its name for an item no path reaches, so writing it would add
    /// a second one that looks the same.
    NameTakenOutOfReach,
    /// It's a pipe, a socket, or a device: there's nothing in it to copy.
    SpecialFile,
}

/// What kind of entry stands at a clash's destination name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum DestinationEntry {
    /// A file.
    File,
    /// A folder.
    Folder,
    /// A symlink, whatever it points at.
    Link,
    /// The destination wouldn't say.
    Unknown,
}

#[cfg(test)]
#[path = "start_answers_tests.rs"]
mod tests;
