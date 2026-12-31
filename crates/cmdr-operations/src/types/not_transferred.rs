//! What a copy or move couldn't transfer and carried on past: the list its result has
//! (`carry_on.rs` fills it). Only an engine told to carry on ever makes one.

use cmdr_fs::app_path::AppPathBuf;
use cmdr_operation_log::types::{
    LoggedNotSureItem, LoggedNotTransferred, LoggedNotTransferredItem, NotTransferredReason,
};
use serde::{Deserialize, Serialize};

use super::WriteOperationError;

/// Where an item that failed was, and the place it was to have at the end, ❌ never one it's staged at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Headed {
    pub item: AppPathBuf,
    pub place: AppPathBuf,
    /// How many of the folders right above `place` this operation hadn't made yet when it was over, so
    /// that a Retry makes them. ❗ Any other was there: one that's missing by then went since.
    pub may_make: usize,
}

/// The items a copy or move left out because each failed for good, while the rest went on, and those
/// it can't tell about.
///
/// ❗ An operation that has one didn't do all it was asked, whatever event it ended with.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct NotTransferred {
    /// How many files these are, the ones `items` has no room for included: a folder that failed
    /// whole counts every file in it, or 1 where the move would have renamed it as the one item it is
    /// (inside one volume). 0 only beside a `not_sure`. ❗ At least so many, where an item
    /// [holds more than anybody could count](NotTransferredItem::holds_uncounted).
    pub files: usize,
    /// The first ones, in the order they failed. Capped, so `files` can be far more.
    pub items: Vec<NotTransferredItem>,
    /// How many files stayed for each reason, in the order each first came up. ❗ All of them, the ones
    /// `items` has no room for included, so they add up to `files`.
    #[serde(default)]
    pub reasons: Vec<NotTransferredReasonCount>,
    /// Whether a Retry can help any of them, one past the list's cap included.
    #[serde(default)]
    pub retry_may_help: bool,
    /// What the operation was on when a server was lost, where nobody can tell whether it landed. ❗ None
    /// of them failed, so neither `files` nor `items` has them. All of them, uncapped: an operation ends
    /// on the first, so there are as many as it had at work at once.
    #[serde(default)]
    pub not_sure: Vec<NotSureItem>,
    /// What became of all its files, where that's known: once it went through, and on a row the queue keeps.
    #[serde(default)]
    pub tally: Option<TransferTally>,
    /// The job this one was a Retry of. Only on a row the queue keeps.
    #[serde(default)]
    pub retry_of: Option<RetryOf>,
}

/// How many files one reason kept where they were.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct NotTransferredReasonCount {
    /// Why they stayed.
    pub reason: NotTransferredReason,
    /// How many.
    pub files: usize,
}

/// What became of every file of a copy or move, so that the numbers add up to `total`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct TransferTally {
    /// Every file it was to take.
    pub total: usize,
    /// Copied; for a move, moved, so that the original is gone.
    pub done: usize,
    /// A move only: landed, with the original still in its old place too.
    pub in_both_places: usize,
    /// Left out by an answer or a rule, a file that already existed among them.
    pub skipped: usize,
    /// Brought by the stopped job this one takes the rest of, so left as it is.
    pub brought_before: usize,
    /// Failed, each for its own reason ([`NotTransferred::files`]).
    pub not_transferred: usize,
    /// Nobody can tell ([`NotTransferred::not_sure`]).
    pub not_sure: usize,
    /// It stopped before it got to these.
    pub not_reached: usize,
    /// The bytes of what landed.
    pub bytes: u64,
    /// For a move: it's sure that nothing got to its new place, and that no original left its old one, by
    /// this run or the ones before it. `false` whenever there's a doubt.
    pub nothing_moved: bool,
    /// How long it ran, in milliseconds, on a row the queue keeps.
    pub elapsed_ms: Option<u64>,
}

impl TransferTally {
    /// Whether it got somewhere and has something left to do: ❗ a file in both places is, for a move. What an
    /// answer or a rule left out isn't.
    pub(crate) fn stopped_midway(&self, is_move: bool) -> bool {
        let brought_before = if is_move { 0 } else { self.brought_before };
        self.not_reached < self.total && self.done + self.skipped + brought_before < self.total
    }
}

/// The job a Retry took the rest of, so that its ending can speak of the whole.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct RetryOf {
    /// How many files the first job was to take.
    pub total: usize,
    /// How many of them had made it before this Retry.
    pub done: usize,
}

/// One item that may or may not be at the destination now.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct NotSureItem {
    /// Where it was on the source. A move left the original there, except inside one volume: the rename
    /// nobody heard back about is what takes it away, so it's either here or at `place`.
    pub path: String,
    pub is_folder: bool,
    /// Where at the destination it may be.
    pub place: String,
}

/// One item a copy or move couldn't transfer.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct NotTransferredItem {
    /// Where it is, on the source: a move left it there, and every folder above it.
    pub path: String,
    /// Whether it's a folder, none of which was transferred. `false` too where nobody could tell.
    pub is_folder: bool,
    /// How many files it is: 1, or what a folder holds. A folder counts as 1 where it's empty, nobody
    /// could count it, or the move would have renamed it whole.
    pub files: usize,
    /// It's a folder that holds what nobody counted: itself or a folder in it wouldn't open, or the move
    /// would have renamed it whole. `files` says only what is known then, ❌ never what the folder holds.
    pub holds_uncounted: bool,
    /// Why. Its own `path` may name the destination, where that is what refused.
    pub reason: WriteOperationError,
    /// The kind of `reason`, which [`NotTransferred::reasons`] counts by.
    pub kind: NotTransferredReason,
    /// Something that was at the destination before still has the name this was to take: after a
    /// failed Overwrite, the original.
    pub original_stands: bool,
}

/// How many items one operation lists. Past it they are only counted.
pub(crate) const NOT_TRANSFERRED_CAP: usize = 500;

impl NotTransferred {
    /// A list of `files` files with nothing known about the operation around it. ❗ `reasons` are `items`'
    /// own, so a list that holds only some of them says its own.
    pub(crate) fn of(files: usize, items: Vec<NotTransferredItem>, not_sure: Vec<NotSureItem>) -> Self {
        let reasons = count_reasons(items.iter().map(|item| (item.kind, item.files)));
        Self {
            files,
            items,
            retry_may_help: reasons.iter().any(|count| count.reason.retry_may_help()),
            reasons,
            not_sure,
            tally: None,
            retry_of: None,
        }
    }

    /// The numbers without the items, for the queue's broadcast: every update carries every kept row, and
    /// 20 of them with 500 items each are megabytes.
    pub(crate) fn numbers_only(&self) -> Self {
        Self {
            files: self.files,
            items: Vec::new(),
            reasons: self.reasons.clone(),
            retry_may_help: self.retry_may_help,
            not_sure: self.not_sure.clone(),
            tally: self.tally,
            retry_of: self.retry_of,
        }
    }

    /// The list as the history keeps it and an agent gets it: each reason as a kind, without the OS's words.
    pub fn for_the_log(&self) -> LoggedNotTransferred {
        let item = |item: &NotTransferredItem| LoggedNotTransferredItem {
            path: item.path.clone(),
            is_folder: item.is_folder,
            files: item.files as u64,
            holds_uncounted: item.holds_uncounted,
            reason: item.kind,
            original_stands: item.original_stands,
        };
        let not_sure = |item: &NotSureItem| LoggedNotSureItem {
            path: item.path.clone(),
            is_folder: item.is_folder,
            place: item.place.clone(),
        };
        LoggedNotTransferred {
            files: self.files as u64,
            items: self.items.iter().map(item).collect(),
            not_sure: self.not_sure.iter().map(not_sure).collect(),
        }
    }
}

/// `items`' files added up for each reason, in the order each first came up.
pub(crate) fn count_reasons(
    items: impl Iterator<Item = (NotTransferredReason, usize)>,
) -> Vec<NotTransferredReasonCount> {
    let mut reasons: Vec<NotTransferredReasonCount> = Vec::new();
    for (reason, files) in items {
        match reasons.iter_mut().find(|known| known.reason == reason) {
            Some(known) => known.files += files,
            None => reasons.push(NotTransferredReasonCount { reason, files }),
        }
    }
    reasons
}

/// Only what `carry_on.rs` goes on past ever gets here, so the rest has no kind of its own.
pub(crate) fn kind_of(error: &WriteOperationError) -> NotTransferredReason {
    use NotTransferredReason as Kind;
    use WriteOperationError as E;
    match error {
        E::SourceNotFound { .. } => Kind::SourceGone,
        E::SourceDamaged { .. } => Kind::SourceDamaged,
        E::PermissionDenied { .. } => Kind::PermissionDenied,
        E::FileLocked { .. } => Kind::Locked,
        E::FileInUse { .. } | E::DeletePending { .. } => Kind::InUse,
        E::NameTooLong { .. } => Kind::NameTooLong,
        E::InvalidName { .. } => Kind::NameRefused,
        E::DestinationExists { .. } => Kind::PlaceTaken,
        E::CantTellIfSameFile { .. } => Kind::CantTellIfSameFile,
        E::SourceChanged { .. } => Kind::SourceChanged,
        E::SourceInColdStorage { .. } => Kind::InColdStorage,
        E::LinkNeedsConsent { .. } | E::LinksNeedDeveloperMode { .. } => Kind::LinkRefused,
        E::LinksNotSupported { .. } => Kind::LinkNotHeld,
        E::SymlinkLoop { .. } => Kind::LinkLoop,
        E::ArchiveEntryDamaged { .. } => Kind::DamagedInArchive,
        E::DestinationNotFound { .. } | E::DestinationNotAFolder { .. } => Kind::FolderGone,
        _ => Kind::Other,
    }
}
