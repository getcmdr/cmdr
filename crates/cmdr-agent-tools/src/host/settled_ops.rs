//! The `SettledOps` seam: how recently finished operations ended, and a signal that fires when
//! one settles, parks, changes state, or gets on.
//!
//! The engine forgets an operation the moment it settles, so its ending survives only where the
//! host recorded it (the app's terminal ring, `crates/cmdr-ui-state/src/terminal_ops.rs`). The signal is what
//! lets `operation_status` wait without polling.

use cmdr_fs::pluralize::{grouped, pluralize_grouped};
use cmdr_operation_log::types::{LoggedNotTransferred, OperationId};
use cmdr_operations::{SkippedItems, WriteOperationError, WriteOperationType};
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
}

impl SettledOp {
    /// How many of its items a copy or move didn't do, where it knows. The ones it only copied for want of
    /// a date have a sentence of their own.
    fn not_done(&self) -> Option<u64> {
        match &self.skipped {
            SkipList::Known(skipped) => skipped
                .not_done
                .map(|not_done| not_done.saturating_sub(self.originals_kept)),
            SkipList::Pending | SkipList::Unrecorded => None,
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
