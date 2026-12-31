//! The `SettledOps` seam: how recently finished operations ended, and a signal that fires when
//! one settles, parks, changes state, or gets on.
//!
//! The engine forgets an operation the moment it settles, so its ending survives only where the
//! host recorded it (the app's terminal ring, `crates/cmdr-ui-state/src/terminal_ops.rs`). The signal is what
//! lets `operation_status` wait without polling.

use cmdr_fs::pluralize::{grouped, pluralize_grouped};
use cmdr_operation_log::types::{LoggedNotTransferred, OperationId};
use cmdr_operations::{SkipCause, SkippedItem, SkippedItems, WriteOperationError, WriteOperationType};
use serde::{Deserialize, Serialize};
use tokio::sync::watch;

/// The host's record of settled operations, and the change signal over it.
pub trait SettledOps: Send + Sync {
    /// How `operation_id` ended, while the host still remembers it. `None` for an operation
    /// that's still going, one never seen, or one old enough to have dropped off the record.
    fn settled(&self, operation_id: &OperationId) -> Option<SettledOp>;

    /// A receiver whose value changes each time any operation settles, parks on a question
    /// (a name clash, sources gone, Locked items), or goes from one state to another (paused, started,
    /// taken out of the queue), and each time `progress_of` publishes progress, when one is named.
    /// Subscribe BEFORE reading state, then wait on `changed()`: a settle between the read and the wait
    /// still wakes it.
    fn subscribe(&self, progress_of: Option<&OperationId>) -> watch::Receiver<u64>;
}

/// How one operation ended, as the host recorded it at its terminal event.
#[derive(Debug, Clone)]
pub struct SettledOp {
    /// What kind of operation it was.
    pub operation_type: WriteOperationType,
    /// Completed, partly done, cancelled, or failed.
    pub ending: SettledEnding,
    /// Files it did, ❌ never the skipped ones too, when its ending reports them: the number its history has.
    /// A move's leaves out [`originals_kept`](Self::originals_kept).
    pub files_done: Option<u64>,
    /// Files it left out, whyever, when its ending reports them: the ones the trash refused too.
    pub files_skipped: Option<u64>,
    /// Bytes it wrote, when its ending reports them.
    pub bytes_done: Option<u64>,
    /// Of the files a move did, how many it only copied: their originals stay because the device gives no
    /// dates, and Cmdr asks the person whether to delete them. 0 for everything else.
    pub originals_kept: u64,
    /// Why it stopped, for a failed one: the engine's typed reason.
    pub error: Option<WriteOperationError>,
    /// What it left out, and why (a protected entry, a link, a name already taken).
    pub skipped: SkipList,
    /// What a copy or move couldn't bring over and carried on past, or isn't sure of, however it ended.
    pub not_transferred: Option<LoggedNotTransferred>,
    /// All of a copy was written, and the drive or the server didn't confirm that it's safe there. Like the two
    /// below, no count above has it.
    pub not_confirmed: bool,
    /// Items a move left in the old place that no count has: they turned up there while it ran, or
    /// may hold something their copy doesn't.
    pub stayed_in_source: u64,
    /// Files the archive it read from holds that Cmdr won't take out: their names aren't safe, or another
    /// entry has their place. Of the whole archive, whichever items were asked for.
    pub archive_files_left_out: u64,
}

impl SettledOp {
    /// How many of its items a copy or move didn't do, where it knows. The ones it only copied for want of
    /// a date have a sentence of their own.
    fn not_done(&self) -> Option<u64> {
        match &self.skipped {
            SkipList::Known(skipped) => skipped
                .not_done
                .map(|not_done| not_done.saturating_sub(self.originals_kept)),
            SkipList::Pending | SkipList::Unrecorded | SkipList::Forgotten => None,
        }
    }

    /// Whether it left a whole folder out without counting its files, so the counts say less than stayed.
    fn has_uncounted_folder(&self) -> bool {
        matches!(&self.skipped, SkipList::Known(skipped)
            if skipped.items.iter().any(|item| item.whole_folder && item.files_inside.is_none()))
    }

    /// What an agent has to know and do when an operation did less than it was asked: exact
    /// counts, ❌ never a file's name. `None` when it did everything, as far as its ending says.
    #[must_use]
    pub fn left_behind(&self) -> Option<String> {
        let sentences: Vec<String> = [self.originals_stay(), self.left_out(), self.in_doubt()]
            .into_iter()
            .flatten()
            .chain(self.beside_the_counts())
            .collect();
        (!sentences.is_empty()).then(|| sentences.join(" "))
    }

    /// What a move says of the originals it left for want of a date. ❗ Only the person decides about
    /// those, so an agent hears that they stayed and that nothing is left for it to do.
    fn originals_stay(&self) -> Option<String> {
        (self.originals_kept > 0).then(|| {
            format!(
                "{} copied, but the originals stay in the old place: the device gives no dates, so Cmdr can't tell \
                 whether they changed since. Only the user decides whether they go, so don't delete them yourself. \
                 Tell the user.",
                pluralize_grouped(self.originals_kept, "file")
            )
        })
    }

    /// What it says of the items nobody can tell about, in no other count.
    fn in_doubt(&self) -> Option<String> {
        let in_doubt = self.not_transferred.as_ref().map_or(0, |list| list.not_sure.len());
        (in_doubt > 0).then(|| {
            format!(
                "Cmdr can't tell whether {} arrived: notTransferred.notSure has where each may be. Look at both \
                 places before you do anything with them.",
                pluralize_grouped(in_doubt as u64, "item")
            )
        })
    }

    /// Whether some items failed, which `notTransferred` lists.
    fn has_failed_items(&self) -> bool {
        self.not_transferred.as_ref().is_some_and(|list| list.files > 0)
    }

    fn left_out(&self) -> Option<String> {
        let (verb, undone, where_left) = match self.operation_type {
            WriteOperationType::Copy => ("copied", "not copied", ""),
            WriteOperationType::Move => (
                "moved",
                "not moved",
                " They're still in the old place, maybe their only copy, so don't delete it.",
            ),
            WriteOperationType::Delete
            | WriteOperationType::Trash
            | WriteOperationType::Rename
            | WriteOperationType::Tag
            | WriteOperationType::ArchiveEdit
            | WriteOperationType::Sync
            | WriteOperationType::Attributes => return self.left_undone(),
            // Its list says what it didn't pack, and one that stopped made no archive.
            WriteOperationType::Compress => {
                let left = self.files_skipped.filter(|left| *left > 0)?;
                return Some(format!(
                    "{} not packed. leftOut says which and why. Tell the user.",
                    pluralize_grouped(left, "item")
                ));
            }
            // One item, which its ending alone speaks for.
            WriteOperationType::CreateFolder | WriteOperationType::CreateFile | WriteOperationType::Edit => {
                return None;
            }
        };
        let stopped = self.ending.stopped_early();
        let counts = match (self.files_done, self.not_done()) {
            (_, Some(0)) => return None,
            (Some(done), Some(left)) => {
                format!(
                    "{} {verb}, {} {undone}.",
                    pluralize_grouped(done, "item"),
                    grouped(left)
                )
            }
            (None, Some(left)) => format!("{} {undone}.", pluralize_grouped(left, "item")),
            (_, None) if stopped => {
                return Some(format!(
                    "It stopped early, and Cmdr can't say how many items were {undone}. Compare both places before you delete anything."
                ));
            }
            // Its list is forgotten, and how many it left out isn't.
            (_, None) => {
                let left = self.files_skipped.filter(|left| *left > 0)?;
                let which = match self.has_failed_items() {
                    true => "notTransferred says which it couldn't, and why. Compare both places for any others",
                    false => "Compare both places to see which",
                };
                return Some(format!(
                    "{} {undone}.{where_left} {which}, and tell the user.",
                    pluralize_grouped(left, "item")
                ));
            }
        };
        let next = match (stopped, self.has_failed_items()) {
            (true, false) => {
                " It stopped before it reached them all: start another one for the rest. leftOut has only the ones it chose to leave."
            }
            (true, true) => {
                " It stopped before it reached them all: start another one for the rest. leftOut has only the ones it chose to leave, and notTransferred the ones it couldn't bring over by then."
            }
            (false, false) => " leftOut says which and why. Tell the user.",
            (false, true) => {
                " notTransferred says which it couldn't bring over and why, and leftOut which it chose to leave. Tell the user."
            }
        };
        let uncounted = match self.has_uncounted_folder() {
            true => " Files in a folder with filesInside null may be missing from these counts.",
            false => "",
        };
        Some(format!("{counts}{uncounted}{where_left}{next}"))
    }

    /// [`Self::left_behind`] for the kinds that keep no list: only how many, as their ending says.
    fn left_undone(&self) -> Option<String> {
        let done = self
            .files_done
            .map_or_else(String::new, |done| format!("{} done", pluralize_grouped(done, "item")));
        if self.ending.stopped_early() {
            let done = if done.is_empty() {
                done
            } else {
                format!(", with {done}")
            };
            return Some(format!(
                "It stopped early{done}. Look at the items you named to see which are left."
            ));
        }
        let left = self.files_skipped.filter(|left| *left > 0)?;
        let done = if done.is_empty() { done } else { format!("{done}, ") };
        Some(format!(
            "{done}{} left as they were. Look at the items you named to see which, and tell the user.",
            grouped(left)
        ))
    }

    /// What it says beside its counts, each a reason not to delete anything yet.
    fn beside_the_counts(&self) -> impl Iterator<Item = String> {
        let stayed = (self.stayed_in_source > 0).then(|| {
            format!(
                "{} stayed in the old place: new there since the move began, or it may hold something its copy \
                 doesn't. Look before you delete anything there.",
                pluralize_grouped(self.stayed_in_source, "item")
            )
        });
        let left_out = (self.archive_files_left_out > 0).then(|| {
            format!(
                "The archive holds {} Cmdr can't take out, so don't delete it. Tell the user.",
                pluralize_grouped(self.archive_files_left_out, "file")
            )
        });
        let (links, swaps) = match &self.skipped {
            SkipList::Known(skipped) => (skipped.archive_links_left_out, skipped.swaps_left_out),
            SkipList::Pending | SkipList::Unrecorded | SkipList::Forgotten => (0, 0),
        };
        let links = (links > 0).then(|| {
            format!(
                "{} in the archive not extracted, so don't delete it. Tell the user.",
                pluralize_grouped(links, "link")
            )
        });
        let swaps = (swaps > 0).then(|| {
            format!(
                "{} to swap names not renamed: this volume can't swap them in one go. Tell the user.",
                pluralize_grouped(swaps, "item")
            )
        });
        let unconfirmed = self.not_confirmed.then(|| {
            "All of it was written, but the destination didn't confirm that it's safely stored, so a power cut or a \
             pulled drive could still lose it. Keep the originals, and tell the user."
                .to_string()
        });
        [stayed, left_out, links, swaps, unconfirmed].into_iter().flatten()
    }
}

/// What a settled operation left out, as the journal keeps it ([`SettledOp::for_the_log`]): all that
/// `operation_status` reads off the host's own record to say so, and the journal's columns don't have.
///
/// ❗ A record a newer Cmdr wrote with something this one doesn't know doesn't read, so its operation is one
/// nobody can tell about, ❌ never one that left nothing out. A new field needs a default that says "not told".
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct LeftOutRecord {
    /// [`SettledOp::files_skipped`]: the journal's own count lacks what the trash refused.
    files_skipped: Option<u64>,
    /// `None` for an operation that keeps no list.
    list: Option<ListRecord>,
    not_confirmed: bool,
    stayed_in_source: u64,
    archive_files_left_out: u64,
}

/// [`SkippedItems`], with the parts that don't cross the wire.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ListRecord {
    total: u64,
    items: Vec<ItemRecord>,
    /// ❗ Without [`SettledOp::originals_kept`], which the journal counts by itself and a person may still have
    /// deleted later.
    not_done: Option<u64>,
    archive_links_left_out: u64,
    swaps_left_out: u64,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ItemRecord {
    path: String,
    reason: SkipCause,
    whole_folder: bool,
    files_inside: Option<u64>,
}

impl SettledOp {
    /// What it left out, for the journal's `left_out`. `None` while its list isn't in yet, or for good.
    #[must_use]
    pub fn for_the_log(&self) -> Option<String> {
        let list = match &self.skipped {
            SkipList::Pending | SkipList::Forgotten => return None,
            SkipList::Unrecorded => None,
            SkipList::Known(skipped) => Some(ListRecord {
                total: skipped.total,
                items: (skipped.items.iter())
                    .map(|item| ItemRecord {
                        path: item.path.clone(),
                        reason: item.reason,
                        whole_folder: item.whole_folder,
                        files_inside: item.files_inside,
                    })
                    .collect(),
                not_done: self.not_done(),
                archive_links_left_out: skipped.archive_links_left_out,
                swaps_left_out: skipped.swaps_left_out,
            }),
        };
        let record = LeftOutRecord {
            files_skipped: self.files_skipped,
            list,
            not_confirmed: self.not_confirmed,
            stayed_in_source: self.stayed_in_source,
            archive_files_left_out: self.archive_files_left_out,
        };
        serde_json::to_string(&record).ok()
    }

    /// This operation with what the journal's `record` says it left out ([`Self::for_the_log`]). With none, or
    /// one that doesn't read, its list is [`SkipList::Forgotten`].
    #[must_use]
    pub(crate) fn told_by_the_log(self, record: Option<&str>) -> Self {
        let Some(record) = record.and_then(|record| serde_json::from_str::<LeftOutRecord>(record).ok()) else {
            return Self {
                skipped: SkipList::Forgotten,
                ..self
            };
        };
        let skipped = record.list.map_or(SkipList::Unrecorded, |list| {
            SkipList::Known(SkippedItems {
                total: list.total,
                items: (list.items.into_iter())
                    .map(|item| SkippedItem {
                        path: item.path,
                        reason: item.reason,
                        whole_folder: item.whole_folder,
                        files_inside: item.files_inside,
                    })
                    .collect(),
                not_done: list.not_done.map(|left| left + self.originals_kept),
                archive_links_left_out: list.archive_links_left_out,
                swaps_left_out: list.swaps_left_out,
            })
        });
        Self {
            files_skipped: record.files_skipped.or(self.files_skipped),
            skipped,
            not_confirmed: record.not_confirmed,
            stayed_in_source: record.stayed_in_source,
            archive_files_left_out: record.archive_files_left_out,
            ..self
        }
    }
}

/// Where a settled operation's skip list stands. It arrives with `write-settled`, after the
/// ending, so the host's record spends a moment [`Pending`](Self::Pending), and a read in that
/// moment must not answer "completed" as if nothing stayed behind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SkipList {
    /// The ending is recorded and `write-settled` hasn't followed yet: the operation isn't at rest.
    Pending,
    /// What it left out: `total: 0` means nothing, which is an answer too.
    Known(SkippedItems),
    /// This operation keeps no list (a delete, a rename, a tag).
    Unrecorded,
    /// Nobody has it any more: an older Cmdr didn't write it down, or Cmdr stopped before it could.
    Forgotten,
}

/// How an operation ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettledEnding {
    /// It finished.
    Completed,
    /// It went through and left behind what it couldn't bring over ([`SettledOp::not_transferred`]). ❌ Never
    /// told as [`Completed`](Self::Completed).
    PartlyDone,
    /// Someone stopped it, keeping what it had written.
    Cancelled,
    /// It couldn't finish.
    Failed,
}

impl SettledEnding {
    /// The word an agent reads.
    pub fn token(self) -> &'static str {
        match self {
            Self::Completed => "completed",
            Self::PartlyDone => "partlyDone",
            Self::Cancelled => "cancelled",
            Self::Failed => "failed",
        }
    }

    /// Whether it ended before it got to every item.
    fn stopped_early(self) -> bool {
        match self {
            Self::Completed | Self::PartlyDone => false,
            Self::Cancelled | Self::Failed => true,
        }
    }
}
