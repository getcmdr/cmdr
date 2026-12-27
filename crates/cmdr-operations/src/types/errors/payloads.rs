//! The typed payloads `WriteOperationError`'s variants carry: which side
//! refused, what a refusal's errno says, why a name or a trash was refused, what
//! a mounted drive or the home folder had to do with it, and the oversized files.
//! Leaf types with no behavior of their own, re-exported from `errors.rs` with
//! `pub use payloads::*`, so every `types::` path holds and `bindings.ts` doesn't
//! move.

use cmdr_archive::read::QuarantineReason;
use cmdr_fs::volume::VolumeId;
use serde::{Deserialize, Serialize};

/// Which half of a transfer refused the write, for [`super::WriteOperationError::ReadOnlyDevice`].
///
/// The two are different sentences, not different wordings of one: a read-only
/// DESTINATION means "put it somewhere else", a read-only SOURCE means "you can
/// copy out of here, you just can't move out of here", because a move needs a
/// delete the source will never do.
///
/// ❌ Never decide this by inspecting a path or a message. The refusing site
/// knows which half it was looking at and says so.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum ReadOnlySide {
    /// The SOURCE can't give up its files. A copy out of it works; a move
    /// doesn't, because the source half of the move could never happen.
    Source,
    /// The DESTINATION takes no writes, so nothing can land there.
    Destination,
}

/// Which half of a transfer refused on permission grounds, for
/// [`super::WriteOperationError::PermissionDenied`].
///
/// Copying OUT of a folder that refuses reads and copying INTO one that refuses
/// writes are different fixes, and without this they read identically. Filled
/// by the site that knows which volume it asked (`map_volume_error`'s
/// `PathRole`, the destination probes); `None` where nothing says, such as a
/// `rename(2)` whose errno can't tell its two parents apart.
///
/// ❌ Never decide this by inspecting a path or a message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum PermissionSide {
    /// The item being read, or the original a move removes.
    Source,
    /// Where the item was being written.
    Destination,
}

/// Which half of a transfer a volume is, for the copy that names it.
///
/// ❌ Never decided by comparing paths after the fact: the engine is handed both
/// sides when the operation starts and says which one it means.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum TransferRole {
    /// The volume the files came FROM.
    Source,
    /// The volume the files were going TO.
    Destination,
}

/// The volume that left the mount table while a transfer was running.
///
/// ❗ Every field is captured when the transfer STARTS. A volume that vanishes is
/// gone from the volume list and from the mount table by the time the error is
/// worded, so a lookup then would answer nothing and the sentence would have no
/// drive to name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DisconnectedSide {
    /// Which half of the transfer this volume was.
    pub role: TransferRole,
    /// The volume id, so a surface can match it against its own records.
    #[serde(with = "cmdr_fs::volume::stored_volume_id")]
    #[specta(type = String)]
    pub volume_id: VolumeId,
    /// The volume's display name, for the sentence.
    pub volume_name: String,
    /// The OTHER volume's display name: where the files that made it are, or
    /// where the ones that didn't still sit.
    pub counterpart_name: String,
}

/// What a permission refusal's errno says about whether administrator rights
/// could change the answer, for [`super::WriteOperationError::PermissionDenied`].
///
/// Rust folds `EACCES` and `EPERM` into one `ErrorKind::PermissionDenied`, and the
/// two are opposite advice: one is a folder an administrator could write to, the
/// other is macOS itself refusing, where administrator rights change nothing.
/// Derived from the errno by [`super::WriteOperationError::permission_denied`], the only
/// thing that builds the variant, so the two can't disagree.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum PermissionRefusal {
    /// `EACCES`: the folder's own permissions say no. An administrator could.
    FolderPermissions,
    /// `EPERM`: the OS itself says no (System Integrity Protection, an immutable
    /// flag, a privacy protection). Administrator rights change nothing.
    SystemProtected,
    /// No errno to classify: a backend that words its own refusals (MTP, SMB), or
    /// an errno outside the two above.
    Unclassified,
    /// An object store account (S3) refused: its keys may lack the permission, or
    /// the provider may have paused the account (a usage cap, a billing hold).
    /// One answer covers both, so the advice names both.
    ObjectStoreAccount,
    /// A phone (ADB, MTP) refused: Android keeps the path for the system and its
    /// apps. ❌ Never macOS or Finder advice.
    Phone,
    /// A connected server (SFTP, WebDAV, NFS, or a mounted SMB/AFP/NFS share) refused
    /// the account or identity it was connected with. ❌ Never macOS or Finder advice,
    /// even when the backend carries an errno (NFS's `NFS3ERR_ACCES` is `EACCES`).
    Server,
}

impl From<cmdr_fs::volume::RemoteRefuser> for PermissionRefusal {
    fn from(refuser: cmdr_fs::volume::RemoteRefuser) -> Self {
        match refuser {
            cmdr_fs::volume::RemoteRefuser::Phone => Self::Phone,
            cmdr_fs::volume::RemoteRefuser::Server => Self::Server,
            cmdr_fs::volume::RemoteRefuser::ObjectStore => Self::ObjectStoreAccount,
        }
    }
}

impl PermissionRefusal {
    /// Reads a raw errno as one of the three answers above, by its class.
    pub fn from_errno(errno: Option<i32>) -> Self {
        match errno.map(cmdr_fs::os_error::OsErrorClass::of_code) {
            Some(cmdr_fs::os_error::OsErrorClass::AccessDenied) => Self::FolderPermissions,
            Some(cmdr_fs::os_error::OsErrorClass::NotPermitted) => Self::SystemProtected,
            _ => Self::Unclassified,
        }
    }
}

/// Why a name can't be a fresh-ZIP entry, for
/// [`super::WriteOperationError::ArchiveEntryNameRefused`]. Mirrors the archive
/// reader's own quarantine reasons (`cmdr_archive::read::QuarantineReason`), which
/// decide it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum ArchiveNameRefusal {
    /// A `..` component, once `\` reads as a separator.
    ParentTraversal,
    /// Deeper than the reader's component limit.
    TooDeep,
    /// A longer path than the reader takes, which is also more than a zip can hold.
    TooLong,
    /// Nothing left once separators and `.` components go.
    Empty,
}

impl super::WriteOperationError {
    /// The refusal of `entry`, a name the archive reader quarantines for `reason`.
    pub(crate) fn refused_entry_name(entry: String, reason: QuarantineReason) -> Self {
        let reason = match reason {
            QuarantineReason::ParentTraversal => ArchiveNameRefusal::ParentTraversal,
            QuarantineReason::TooDeep => ArchiveNameRefusal::TooDeep,
            QuarantineReason::TooLong => ArchiveNameRefusal::TooLong,
            QuarantineReason::Empty => ArchiveNameRefusal::Empty,
        };
        Self::ArchiveEntryNameRefused { entry, reason }
    }
}

/// Which limit of the archive reader a fresh archive would run into, for
/// [`super::WriteOperationError::ArchiveTooBigToOpen`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum ArchiveReadLimit {
    /// The number of items, folders and the archive's own root included, so an
    /// archive opens with fewer than `max` of them.
    Items,
    /// The bytes every item's path adds up to.
    PathBytes,
    /// The memory a 7z's list of files takes to read, in bytes.
    ListMemory,
}

/// Why a transfer that names its items one by one refused to start, for
/// [`super::WriteOperationError::NamedLeavesRefused`]. Every one is checked before the
/// operation is admitted, so nothing was written (`transfer/DETAILS.md` §
/// "Named destinations").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum NamedLeavesRefusal {
    /// A name was given for an item the transfer doesn't carry. `path` is that item.
    NotASource,
    /// Two items would land under one name, compared ignoring case and Unicode
    /// form, so on many disks one would replace the other. `path` is where they'd land.
    SameName,
    /// An item would land where another item of the same transfer is, replacing
    /// it before it's read or moved. `path` is where it would land.
    OntoASource,
    /// An item already sits in the destination folder, so naming it there is a
    /// rename, not a transfer. `path` is that item.
    AlreadyInDestination,
    /// The route can't take a name per item: an archive changeset (copy or move
    /// into a zip, move out of one). `path` is the destination.
    RouteCannotName,
}

/// What a refused operation would have done to a mounted drive, for
/// [`super::WriteOperationError::MountedVolumeInside`]. Each is its own sentence: a
/// MOVE of the folder holding the drive and an Overwrite REPLACING a folder
/// both run under a move, so the operation type can't tell them apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum MountedVolumeAction {
    /// A permanent delete would have walked into the drive and emptied it.
    Delete,
    /// An Overwrite would have set aside and removed the folder holding it.
    Replace,
    /// A move onto another volume would have copied the drive's files off it,
    /// then deleted them there.
    Move,
}

/// How a refused delete's source relates to the person's own home folder, for
/// [`super::WriteOperationError::HomeFolder`] and the delete dialog's matching
/// `ScanPreviewRefusal::HomeFolder`. Each gets its own sentence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum HomeFolderRelation {
    /// The source IS the home folder (`~`, `/Users/me/`, a path through a
    /// symlinked folder that lands there).
    IsHome,
    /// The source is a folder that holds the home folder: `/Users`, `/`.
    HoldsHome,
}

/// What a home-folder refusal stopped, for [`super::WriteOperationError::HomeFolder`].
/// Each reads differently: a delete loses the files, a move or a rename leaves
/// macOS looking for the account in the wrong place. A trash is a `Delete`, and
/// a move onto another volume (copy, then delete) is a `Move`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum HomeFolderAction {
    /// A permanent delete or a move to the Trash.
    Delete,
    /// A move, on the same disk or onto another volume.
    Move,
    /// A rename in place, F2's or a batch's.
    Rename,
}

/// Why a selected item can't be deleted whole. The first two are a folder nothing can be taken out of, which
/// also keeps the folder itself from the Trash (`delete/unwritable_folders.rs`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum FolderWriteBlock {
    /// Another account owns it. Only that account or an administrator can change it.
    OwnedByAnotherUser,
    /// It's ours, with write access turned off, so we can turn it on.
    ReadOnly,
    /// An item wears a lock its owner can take off: Finder's Locked.
    Locked,
}

/// A selected item a permanent delete couldn't remove whole, from the delete preview.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct BlockedDeleteSource {
    /// The selected item, as the engine spells it.
    pub path: String,
    /// Why: the item itself, or something inside it. Another owner's folder wins over a read-only
    /// one, and either over a lock.
    pub block: FolderWriteBlock,
    /// The first thing that wears the lock, for a `locked` one: the item itself, or something deep inside it.
    pub lock: Option<String>,
}

/// Why the OS wouldn't take something to the Trash.
///
/// ❗ Classified from the `NSError` domain and code at the boundary, ❌ never from
/// its words: the wording is localized and reformats between releases, and
/// `error-string-match` forbids it. Each OS arm of `delete/trash/platform/` is the
/// one place that decides for its OS (macOS: the `NSError`; Windows: the Shell's `HRESULT`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum TrashRefusalKind {
    /// macOS said we may not touch the item at all (`NSFileWriteNoPermissionError`,
    /// `NSFileReadNoPermissionError`, or a POSIX `EPERM`/`EACCES`).
    NotPermitted,
    /// A permission refusal where the item itself carries a lock flag (Finder's
    /// Locked, `chflags uchg`). macOS answers it with the same 513 as any other
    /// permission refusal, so it's read from the item, at the refusal.
    Locked,
    /// A permission refusal where the item isn't locked but the folder holding it
    /// takes no writes from us (`access(W_OK)` on the parent), which a move to the
    /// Trash needs. Same 513 again; read from the folder, at the refusal.
    FolderNotWritable,
    /// A permission refusal where another account owns the item and its folder is
    /// sticky (`chmod +t`, like `/tmp`): such a folder lets only each item's owner
    /// (or the folder's) move it, which `access(W_OK)` on the folder can't see.
    /// Finder gets past it with an administrator's password; we can't.
    OwnedByAnotherUser,
    /// A permission refusal of a FOLDER that takes no writes from us and belongs to another
    /// account, in a folder we may change. Moving a folder to another parent rewrites its
    /// `..` entry, which needs write access to the folder itself. Finder gets past it with an
    /// administrator's password.
    FolderOwnedByAnotherUser,
    /// The same, for a folder of ours whose write access is turned off, so the person can
    /// turn it on and try again.
    FolderReadOnly,
    /// A permission refusal where the item carries a rule against deleting it (an access
    /// control entry denying `delete`), as macOS puts on its own folders, like
    /// `~/Public/Drop Box`. No grant and no permission of the person's changes it.
    ProtectedFromDeletion,
    /// The item is in the Trash already. macOS would answer a second move as done and leave
    /// everything as it was, so Cmdr never asks.
    AlreadyInTrash,
    /// A permission refusal where the item and its folder are fine but the Trash
    /// the item would land in EXISTS and refuses writes from us with `EACCES` or
    /// `EPERM` (`access(W_OK)` on `trash_dir_for_path`), as after a migration leaves
    /// `~/.Trash` owned by someone else. ❌ Never a missing Trash folder (errno 2): a
    /// File Provider names one that doesn't exist (cmdr-reports#164). A permanent
    /// delete still works, since it never touches the Trash.
    TrashNotWritable,
    /// Another program holds the item open without letting it move (Windows' sharing or
    /// lock violation from the Shell). Retryable: closing it there lets the move through.
    InUse,
    /// macOS couldn't find a Trash for the item's volume
    /// (`NSFeatureUnsupportedError`), or on Windows the item's drive keeps no Recycle Bin
    /// (the Shell would have deleted it for good, so Cmdr stopped it).
    /// On macOS it reads as "this volume doesn't have one", and that is what it says for
    /// a File Provider folder the app can't reach, which is why the UI treats it as
    /// permission-adjacent rather than as a fact about the disk.
    NoTrashForVolume,
    /// The item is bigger than its drive's Recycle Bin takes, so the Shell would have deleted
    /// it for good and Cmdr stopped it. A higher limit in the bin's Properties lets it
    /// through, and a permanent delete still works. Only Windows reports it.
    PastBinLimit,
    /// The drive has a Recycle Bin, but the Shell wouldn't move the item into it and would have
    /// deleted it for good, so Cmdr stopped it: a damaged bin, mostly. ❌ No surface offers a
    /// permanent delete for it, since the bin can be repaired. Only Windows reports it.
    BinRefused,
    /// The Recycle Bin can't take an item with this name: Windows' Shell reads a name ending in
    /// a period or space, or a device name (`aux.txt`), as another file, so Cmdr never asks it.
    /// A permanent delete still works, and so does a rename first. Only Windows reports it.
    NameNotRecyclable,
    /// A permission-shaped refusal (or a missing trash) for an item strictly inside a
    /// known cloud drive (`~/Library/CloudStorage/<domain>/`), after every in-process
    /// route was tried. macOS's File Provider daemon refuses `trashItemAtURL` from an
    /// app that didn't create the item (cmdr-reports#164), so this is a fact about the
    /// cloud drive, ❌ never about the item's permissions or the Trash folder. Finder
    /// can still take it, which the dialog offers.
    CloudDriveRefused,
    /// The person turned off Cmdr's control of Finder (System Settings > Privacy &
    /// Security > Automation), so the Finder route never got to try. Only a batch that
    /// asked Finder reports it.
    FinderNotAllowed,
    /// Anything else, including every Linux refusal.
    Other,
}

/// Every reason but `Other`, the one that opens the most doors for the user first: a batch of
/// nine items where one was refused for permission is still a batch where granting a permission
/// might help, and the majority answer would hide that. The reasons read from the item and where
/// it sits come next, each naming a concrete fix the user can make; `FinderNotAllowed` and
/// `CloudDriveRefused` sit with them, since each names its own way through (turning Automation
/// back on; asking Finder).
const RANKED_REFUSALS: [TrashRefusalKind; 16] = [
    TrashRefusalKind::NotPermitted,
    TrashRefusalKind::Locked,
    TrashRefusalKind::FolderNotWritable,
    TrashRefusalKind::OwnedByAnotherUser,
    TrashRefusalKind::FolderReadOnly,
    TrashRefusalKind::FolderOwnedByAnotherUser,
    TrashRefusalKind::ProtectedFromDeletion,
    TrashRefusalKind::FinderNotAllowed,
    TrashRefusalKind::CloudDriveRefused,
    TrashRefusalKind::TrashNotWritable,
    TrashRefusalKind::InUse,
    TrashRefusalKind::PastBinLimit,
    TrashRefusalKind::BinRefused,
    TrashRefusalKind::NoTrashForVolume,
    TrashRefusalKind::NameNotRecyclable,
    TrashRefusalKind::AlreadyInTrash,
];

/// How many of a trash's refused items one reason kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct TrashRefusedReason {
    /// Why they stayed.
    pub reason: TrashRefusalKind,
    /// How many top-level items it kept.
    pub item_count: u32,
}

impl TrashRefusedReason {
    /// Each reason among `reasons` once with its count, the strongest first
    /// ([`RANKED_REFUSALS`]) and `Other` last.
    pub(crate) fn grouped(reasons: impl IntoIterator<Item = (TrashRefusalKind, u32)>) -> Vec<Self> {
        let mut groups: Vec<Self> = Vec::new();
        for (reason, item_count) in reasons {
            match groups.iter_mut().find(|group| group.reason == reason) {
                Some(group) => group.item_count += item_count,
                None => groups.push(Self { reason, item_count }),
            }
        }
        groups.sort_by_key(|group| {
            RANKED_REFUSALS
                .iter()
                .position(|ranked| *ranked == group.reason)
                .unwrap_or(RANKED_REFUSALS.len())
        });
        groups
    }
}

/// A file that exceeds the destination filesystem's per-file size limit.
/// Carried by [`super::WriteOperationError::FilesTooLargeForFilesystem`] so the dialog
/// can list the offenders.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct OversizedFile {
    pub name: String,
    pub size: u64,
}
