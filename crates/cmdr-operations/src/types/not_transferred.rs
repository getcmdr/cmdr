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
    /// What the operation was on when a server was lost, where nobody can tell whether it landed. ❗ None
    /// of them failed, so neither `files` nor `items` has them. All of them, uncapped: an operation ends
    /// on the first, so there are as many as it had at work at once.
    #[serde(default)]
    pub not_sure: Vec<NotSureItem>,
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
    /// Something that was at the destination before still has the name this was to take: after a
    /// failed Overwrite, the original.
    pub original_stands: bool,
}

/// How many items one operation lists. Past it they are only counted.
pub(crate) const NOT_TRANSFERRED_CAP: usize = 500;

impl NotTransferred {
    /// Whether any of these can go the next time. One past the list's cap may.
    pub(crate) fn a_retry_may_help(&self) -> bool {
        let listed: usize = self.items.iter().map(|item| item.files).sum();
        self.files > listed || self.items.iter().any(|item| kind_of(&item.reason).retry_may_help())
    }

    /// The list as the history keeps it and an agent gets it: each reason as a kind, without the OS's words.
    pub fn for_the_log(&self) -> LoggedNotTransferred {
        let item = |item: &NotTransferredItem| LoggedNotTransferredItem {
            path: item.path.clone(),
            is_folder: item.is_folder,
            files: item.files as u64,
            holds_uncounted: item.holds_uncounted,
            reason: kind_of(&item.reason),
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

/// Only what `carry_on.rs` goes on past ever gets here, so the rest has no kind of its own.
fn kind_of(error: &WriteOperationError) -> NotTransferredReason {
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
        E::SymlinkLoop { .. } => Kind::LinkLoop,
        E::ArchiveEntryDamaged { .. } => Kind::DamagedInArchive,
        _ => Kind::Other,
    }
}
