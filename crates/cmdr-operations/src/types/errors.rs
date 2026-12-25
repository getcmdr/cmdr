//! What a write operation refuses with: `WriteOperationError`. The typed
//! payloads its variants carry live in the `errors/payloads.rs` child, re-exported
//! here; how one reads in a log line is the `errors/log_detail.rs` child's.
//!
//! One level down from `types.rs` and re-exported from it, the way `events.rs`
//! is, so every caller keeps its `types::WriteOperationError` path. Same floor
//! rule: ❌ nothing here may `use` a `cmdr-operations` sibling.

use serde::{Deserialize, Serialize};

use super::{LinkDoubt, RecoveredOriginal, StagedLeftovers};

mod log_detail;
mod payloads;
pub use payloads::*;

// ============================================================================
// Error enum (following MountError pattern)
// ============================================================================

/// Errors that can occur during write operations.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(tag = "type", rename_all = "snake_case", rename_all_fields = "camelCase")]
#[allow(
    missing_docs,
    reason = "a wire type: every `///` here reaches `bindings.ts` as JSDoc, so its fields and variants stay as they ship"
)]
pub enum WriteOperationError {
    SourceNotFound {
        path: String,
    },
    /// A same-volume move found its source gone and an item of the same name
    /// already at `destination`: most likely an earlier move whose reply a
    /// dropped connection swallowed (ERR-QYM6X). Kept SEPARATE from
    /// `SourceNotFound`, which reads as "your file is gone" when it's sitting
    /// right where it was asked to go. ❗ Built only from two typed answers
    /// (`NotFound` at the source, an entry at `destination`), ❌ never a guess;
    /// it can't prove the item there is the same one, so it says where to
    /// look rather than calling the move done.
    SourceAlreadyAtDestination {
        path: String,
        destination: String,
    },
    /// The destination folder isn't there (or the volume can't address it), so
    /// there was nowhere to put anything. Kept SEPARATE from `SourceNotFound`
    /// because the two send the user to opposite places: a missing source reads
    /// as "your file is gone" and starts a hunt for data loss, when the file is
    /// sitting untouched and it's the target folder that's missing. Which one a
    /// `VolumeError::NotFound` becomes is decided by the `PathRole` the caller
    /// passes to `map_volume_error`, never guessed from the path.
    DestinationNotFound {
        path: String,
    },
    /// The destination folder couldn't be created because something that isn't
    /// a folder sits where it, or one of the folders above it, has to be.
    /// Refused before anything is written, by the volume engines
    /// (`VolumeError::NotADirectory` out of `create_directory_all`) and the
    /// local one (`ensure_destination_dir`) alike.
    ///
    /// ❗ `path` is the thing IN THE WAY, which is often an ancestor of the
    /// folder the user typed. It is the whole point of the variant: as a
    /// `DestinationNotFound` or a generic `IoError` the dialog named the folder
    /// Cmdr was asked to create, or nothing, and the file to move aside was
    /// never mentioned.
    DestinationNotAFolder {
        path: String,
    },
    /// The volume holding the sources is a phone its provider lists, or a saved
    /// server, that nothing has connected yet, so no volume answers for it.
    /// Refused before anything is read. `path` is the first source as the
    /// caller sent it.
    ///
    /// ❌ Never `DeviceDisconnected`, which tells the user a session dropped
    /// mid-operation, and ❌ never a "volume not found", which reads as a place
    /// that's gone. Opening it in a pane is what connects it.
    SourceNotConnected {
        path: String,
    },
    /// The destination is a phone its provider lists, or a saved server, that
    /// nothing has connected yet. Refused before anything is written. Same
    /// wording rules as `SourceNotConnected`; the two stay separate for the same
    /// reason `SourceNotFound` and `DestinationNotFound` do.
    DestinationNotConnected {
        path: String,
    },
    /// The volume holding the sources left the registry, and nothing lists or
    /// saves it any more: a USB drive or phone that was unplugged, or a server
    /// that went away, under a pane still showing its files. With the volume
    /// gone, nothing here says which it was. Refused before anything is read.
    /// `path` is the first source as the caller sent it.
    ///
    /// ❌ Never `SourceNotConnected`: there's no row to open, so "open it from
    /// the volume switcher" would send the user looking for one. ❌ Never a bare
    /// "volume not found" either, which names an internal id.
    SourceNoLongerConnected {
        path: String,
    },
    /// Overwrite not enabled.
    DestinationExists {
        path: String,
    },
    /// A write the OS refused on permission grounds.
    ///
    /// ❗ Build it with [`WriteOperationError::permission_denied`], ❌ never as a
    /// literal. `refusal` is `errno` read as advice and the two must agree; a
    /// hand-written pair ships a sentence that contradicts the number under it,
    /// and later stops the elevated-operations engine from recognizing a refusal
    /// root could fix. All four construction sites go through the constructor.
    /// Full rationale: `crates/cmdr-operations/DETAILS.md` § "Naming the folder that
    /// refused a write".
    PermissionDenied {
        /// What was being written when the refusal came back.
        path: String,
        /// The OS's own sentence, for the technical-details block ONLY.
        message: cmdr_fs::error_detail::ErrorDetail,
        /// The OS's number for the refusal, so a bug report keeps it. `None` for a
        /// backend that raises its own refusal with no errno behind it.
        errno: Option<i32>,
        /// What that errno says about administrator rights, derived from it.
        refusal: PermissionRefusal,
        /// The folder that refuses writes, PROVED with `access(W_OK)` at the
        /// refusal (`error_classification::refusing_folder`).
        ///
        /// ❗ `None` when nothing could be proved, and the message then stays the
        /// generic one. ❌ Never fill it in from the operation's shape: a
        /// `rename(2)` needs both parents and its errno says nothing about which
        /// one refused, which is how a refused move came to tell a user to check
        /// the destination when it was the source folder that said no.
        refused_folder: Option<String>,
        /// Which half of the transfer refused, when the refusing site knows.
        side: Option<PermissionSide>,
    },
    /// The destination has no room for the transfer, MEASURED before anything was
    /// written, so both numbers are real.
    ///
    /// ❌ Never build one without measuring: a write the destination refused for
    /// lack of room is [`DestinationFull`](Self::DestinationFull), which carries no
    /// sizes, so the dialog can't say "needs 0 bytes but only has 0 bytes".
    InsufficientSpace {
        required: u64,
        available: u64,
        volume_name: Option<String>,
    },
    /// The destination ran out of room (or of quota) partway through, found out
    /// from the write it refused (`ENOSPC`, `EDQUOT`, a backend's `StorageFull`).
    /// Nothing was measured, so there are no sizes to show. `path` is the item
    /// being written when it happened, for the technical details.
    DestinationFull {
        path: String,
    },
    /// Would cause infinite recursion.
    DestinationInsideSource {
        source: String,
        destination: String,
    },
    /// A copy or move out of an archive would land `source` (an entry) on `archive`
    /// itself. Refused up front (`archive_edit/DETAILS.md` § "Onto its own archive").
    LandsOnItsOwnArchive {
        source: String,
        archive: String,
    },
    /// Two of the selected items carry the same name, so they would land on one
    /// destination path and fight over it. Refused before anything is written:
    /// a cross-filesystem move stages both under that one name, and whichever
    /// arrives second meets the first one's files instead of an empty slot.
    /// Carries both paths, so the message can show which two clashed.
    DuplicateSourceNames {
        name: String,
        first: String,
        second: String,
    },
    /// The folder holding `path` lists two items under that one name (a server's `café` composed
    /// and decomposed, which macOS lists alike), and a lookup reaches one of them, whichever row
    /// was picked. Refused before anything is read, moved, or removed (`twin_names.rs`): going
    /// on took the other file (#2229).
    SharesItsName {
        path: String,
    },
    /// An item picked for a copy, a move, or a compress whose folder lists it while no lookup finds
    /// it (`out_of_reach.rs`): it's there, and this computer can't open it by its name. ❌ Never
    /// [`SourceNotFound`](Self::SourceNotFound), which would call it gone. Nothing was touched.
    ItemOutOfReach {
        path: String,
    },
    /// The folder already holds an item under `path`'s name, stored in a form no lookup reaches from
    /// here (a server's decomposed `café` on a share macOS mounted). ❗ Not
    /// [`DestinationExists`](Self::DestinationExists): nothing here can overwrite, rename, or delete
    /// the item in the way. Refused before anything is written (`twin_names.rs`): going on added a
    /// look-alike beside it (#2229).
    NameOutOfReach {
        path: String,
    },
    /// The names a transfer gave its items one by one can't all be honoured,
    /// so it refused before anything was admitted or written. `reason` says
    /// which rule, and `path` is the item, landing path, or destination that
    /// rule is about.
    NamedLeavesRefused {
        path: String,
        reason: NamedLeavesRefusal,
    },
    /// The selected items aren't all served by one volume: some sit on the drive
    /// and some inside a read-only view of it (a backup repo's `Browse snapshots`,
    /// a repository's virtual `.git` folders, the inside of an archive), and one
    /// transfer reads through one volume. Refused before anything is read or
    /// written. `path` is the first item served by a different volume than the
    /// first one, so the message can name what to leave out.
    SourcesSpanVolumes {
        path: String,
    },
    /// A delete, an Overwrite, or a move onto another volume reached a folder
    /// another drive, disk image, or server is mounted on, inside the selection
    /// or as the selection itself. Refused before anything is removed or
    /// copied, as Finder does: going on would empty that volume, often a NAS
    /// other people use. `mount_point` is where it's mounted, so the message
    /// can say which one to eject; `action` is what the operation would have
    /// done to it.
    MountedVolumeInside {
        mount_point: String,
        action: MountedVolumeAction,
    },
    /// A delete, trash, move, or rename named the person's own home folder, or a
    /// folder that holds it. Refused before anything is read, moved, or removed,
    /// whoever asked (a person, MCP, or an AI suggestion): `home_folder.rs`.
    /// `path` is the source as the caller sent it, tilde expanded; `action` is
    /// what was stopped. Other people's home folders stay untouched by this.
    HomeFolder {
        path: String,
        relation: HomeFolderRelation,
        action: HomeFolderAction,
    },
    /// A new or edited ZIP would hold an entry the archive reader quarantines: a name
    /// that climbs out of the archive (a macOS `..\notes.txt` reads as
    /// `../notes.txt`), nests too deep, or turns into nothing. Refused before
    /// anything is written. `entry` is the name as it would be
    /// written, so the message can say which file.
    ArchiveEntryNameRefused {
        entry: String,
        reason: ArchiveNameRefusal,
    },
    /// Two planned fresh-ZIP entries read back as one archive path, so one
    /// would shadow the other (`a\b.txt` next to a real `a/b.txt`: the reader
    /// treats `\` as a separator). Refused from the plan, before a byte is
    /// compressed.
    ArchiveEntryNamesCollide {
        entry: String,
        other: String,
        /// Where both would land inside the archive.
        archive_path: String,
    },
    /// A fresh archive would hold more than Cmdr's own reader takes, so it could
    /// be made but never opened here. Refused from the plan, before a byte is
    /// compressed: packing millions of files first only to fail the read-back
    /// cost hours. `limit` is which of the reader's limits it runs into, `max`
    /// that limit, in items or bytes.
    ArchiveTooBigToOpen {
        limit: ArchiveReadLimit,
        max: u64,
    },
    /// The zip being edited holds two entries under one name. The rewrite
    /// copies through a library that keeps only the later one, so the earlier
    /// copy would silently go (Cmdr's reader shows only the later one too, but
    /// other tools show both). Refused before anything is written. `path` is
    /// the zip, `name` the shared entry name, `None` when the reader couldn't
    /// parse the zip to say which.
    ArchiveDuplicateEntryName {
        path: String,
        name: Option<String>,
    },
    /// The edit would have to keep a password-protected entry of the zip in a
    /// scheme the rewrite can't copy intact (ZipCrypto and WinZip AES copy fine;
    /// see `cmdr_archive`'s `MutationError::EncryptedEntryRetained`). Refused
    /// before anything is written; deleting the entry is fine. `path` is the
    /// zip, `name` the entry.
    ArchiveEncryptedEntry {
        path: String,
        name: String,
    },
    /// The edit would leave an entry of the zip under a FILE entry (`notes/a.txt`
    /// beside a file `notes`), which every reader drops, so it would sit in the
    /// zip unseen. Refused before anything is written. The copy-into planner
    /// asks about that clash first, so this is the backstop. `path` is the zip,
    /// `entry` the entry that would sit under `file`, both inner paths.
    ArchiveEntryUnderFile {
        path: String,
        entry: String,
        file: String,
    },
    /// The zip doesn't list an item the edit was asked to delete, rename, or
    /// replace: it changed since the pane listed it. Refused before anything is
    /// written, even when the edit's other items are there. `path` is the zip,
    /// `name` the missing item's inner path.
    ArchiveEntryNotFound {
        path: String,
        name: String,
    },
    /// The zip being edited isn't provably the one the edit read any more: another app
    /// saved, moved, or deleted it meanwhile. Looked at right before the edit would have
    /// replaced it, so the newer zip stays as it is, and nothing of the edit went into it.
    /// `path` is the zip.
    ArchiveChangedMeanwhile {
        path: String,
    },
    SymlinkLoop {
        path: String,
    },
    /// A folder on a network share may be a link to another folder, and nobody can tell: removing
    /// it would take the other folder's files. Refused before anything is removed. `path` is the
    /// first folder of the selection, `share` the name its volume shows, and `why` says whether the
    /// person may go on (`LinkDoubt::is_switched_off`: they switch the direct connection on
    /// instead). For `LinkDoubt::SameFolder`, `path` is one of the two, and `same_as` the name of
    /// the other, right beside it.
    FoldersMayBeLinks {
        path: String,
        volume_id: String,
        share: String,
        why: LinkDoubt,
        #[serde(default)]
        same_as: Option<String>,
    },
    /// A folder on a mounted share holds a link that leads back up its own path. The mount calls
    /// it a folder that isn't empty, so nothing can remove it from here, and the whole delete is
    /// refused before anything goes. `path` is the link, `leads_to` the folder it leads back to.
    LinkLeadsBack {
        path: String,
        leads_to: String,
    },
    /// The item is a link on a mounted share, and through the mount everything done to it lands on
    /// what it leads to (`cmdr_fs::dir_read::hidden_loops::gives_away_a_link`): a delete takes that
    /// file, and a replace writes over it. So the link and its target are both left alone. `path` is
    /// the link, `share` the name its volume shows, and `why` says what keeps the direct connection,
    /// which could act on the link itself, from being used.
    LinkOnMount {
        path: String,
        volume_id: String,
        share: String,
        why: LinkDoubt,
    },
    /// The item is a link, and its server passes every change on to what the link leads to (Samba
    /// 4.20 and 4.21, over Cmdr's own connection too), so the link and its target were both left
    /// alone (`VolumeError::LinkActsOnTarget`). Only the server itself can change such a link.
    /// Met at the item, so a delete of the folder holding it may have removed others by then.
    LinkActsOnTarget {
        path: String,
    },
    /// The destination's file system refused to hold a symlink the copy carries (no link
    /// operation: `ENOTSUP`, `ENOSYS`; on Windows FAT or exFAT). The link is staged under a
    /// temp name, so whatever held `path`, the name the link was meant to take, is untouched.
    /// ❗ Built from the errno at the link's creation
    /// (`error_classification::classify_link_creation_error`), ❌ never from a message.
    LinksNotSupported {
        path: String,
    },
    /// Windows refused a symlink because Cmdr may not make one (`ERROR_PRIVILEGE_NOT_HELD`: no
    /// Developer Mode, no elevated token), though the drive holds links. Staged and built like
    /// [`LinksNotSupported`](Self::LinksNotSupported).
    LinksNeedDeveloperMode {
        path: String,
    },
    /// An agent's move would carry this protected entry along whole: a rename moves a folder in
    /// one call and can't leave a child behind. `path` is what's protected where it sits
    /// (credentials, a browser profile, Cmdr's data) or where it would land (an autostart place,
    /// a repository's hooks). Refused after admission, before anything moved; only a person's yes
    /// to that move, naming this entry, carries it (`StartAnswers::agreed`, `crate::carried_protected`).
    HoldsProtected {
        path: String,
    },
    /// An agent's move would land an entry at `path`, in protected or autostart ground already
    /// there (a repository's hooks, a launch agents folder) that the person's yes didn't cover,
    /// or in Cmdr's own data. A rename can't leave the entry out, so it refuses after admission,
    /// before anything moved (`crate::carried_protected`).
    LandsProtected {
        path: String,
    },
    Cancelled {
        message: cmdr_fs::error_detail::ErrorDetail,
    },
    /// Device was disconnected during the operation (USB, MTP, etc.).
    ///
    /// `side` says WHICH of the transfer's two volumes left, named as it was
    /// when the operation started: the frontend's volume list drops an unmounted
    /// volume, so by the time this is worded nothing can look the name up any
    /// more. `None` for a backend disconnect with no typed sides behind it (MTP,
    /// SMB), where the copy stays the volume-agnostic one.
    DeviceDisconnected {
        path: String,
        side: Option<DisconnectedSide>,
    },
    /// A move's closing flush couldn't prove the copied files were on disk, so
    /// the move kept every source where it was.
    ///
    /// `path` is what the flush was syncing and `errno` the OS's number for why
    /// it wouldn't; both come from `durability::FlushFailure`. `volume_name` is
    /// the destination volume as the transfer captured it at start.
    MoveNotConfirmed {
        path: String,
        errno: Option<i32>,
        volume_name: Option<String>,
    },
    /// A device or volume refused a write, and [`ReadOnlySide`] says WHICH half
    /// of the transfer it was.
    ///
    /// ❗ The side is load-bearing for the sentence the user reads: a move OFF a
    /// read-only source is refused because the source has no delete to pair with
    /// the copy, and telling that user to "choose a different destination" sends
    /// them to fix the half that was fine.
    ReadOnlyDevice {
        path: String,
        device_name: Option<String>,
        side: ReadOnlySide,
    },
    /// The destination folder takes no writes, found out BEFORE anything was
    /// created or measured (`Volume::write_access_at`).
    ///
    /// ❗ About the FOLDER, never the device: a phone's `/` refuses writes while
    /// its shared storage takes them, so "the phone is read-only" would be a lie.
    /// `reason` carries only what the backend can tell apart; a backend that
    /// can't tell read-only from no permission says `Unexplained`.
    DestinationNotWritable {
        path: String,
        reason: cmdr_fs::volume::UnwritableReason,
    },
    /// A Change attributes start named an item where nothing can change
    /// (`Volume::attribute_model_at` said `Unavailable`): FAT, an OS-mounted share,
    /// a read-only volume, a backend that keeps no attributes, an archive.
    /// Refused before anything is read or written. `path` is that item.
    AttributesUnavailable {
        path: String,
        reason: cmdr_fs::metadata::AttributesUnavailable,
    },
    /// File is locked (macOS immutable flag, "Operation not permitted" on delete).
    FileLocked {
        path: String,
    },
    /// Volume doesn't support trash (network mounts, FAT, etc.).
    TrashNotSupported {
        path: String,
    },
    /// Network connection was interrupted or timed out.
    ConnectionInterrupted {
        path: String,
    },
    /// The destination took every byte of the file and never confirmed it stored
    /// it, even after a wait that grows with the file (an MTP GPS unit,
    /// ERR-K5BBD). Not retried: a resend meets the same stuck device. Whether the
    /// file is there is unknown, so the copy asks the person to look. `path` is
    /// the file being written.
    WriteNotConfirmed {
        path: String,
    },
    /// The file sits behind a link to another server (a DFS link in an SMB share),
    /// and nobody has allowed signing in there, so nothing went to it. Opening the
    /// folder in a pane is where a person can.
    LinkNeedsConsent {
        path: String,
        /// The server the share is on.
        server: String,
        /// The other server the link leads to.
        target: String,
    },
    /// The connection to a SERVER (SMB, SFTP, WebDAV, S3) ended the operation:
    /// Cmdr waited for it to come back and gave up, or couldn't wait at all.
    /// The connection is the cause; `path` (the file it was on) is context only.
    ///
    /// ❗ Only the outage wait's verdict builds it (`volume_outage::lost_connection`,
    /// from typed facts: a transport fault, a session that reads not live, a
    /// backend that's a server), ❌ never a path or a message. A phone (MTP, ADB)
    /// or a local drive keeps `DeviceDisconnected`: unplugged is a device, not a
    /// server.
    ServerConnectionLost {
        path: String,
        /// The server's volume, named as it was when the operation stopped.
        volume_name: String,
        /// How long Cmdr waited for it before stopping, in whole seconds. `None`
        /// when it didn't wait this time (a sign-in only a person can give, or
        /// a file that had already ridden out its share of outages).
        gave_up_after_secs: Option<u64>,
    },
    /// A person switched Cmdr's direct connection to a share this operation runs on off
    /// (`VolumeError::DirectConnectionOff`, SMB-only), so the operation stopped, as after a
    /// lost connection: what it had finished stays. Its own variant so the stopped state says
    /// whose doing it was: ❌ never retried, and ❌ never carried on over the OS mount by itself.
    DirectConnectionOff {
        path: String,
        /// The share, named as its volume names itself.
        volume_name: String,
    },
    /// A delete waited out a dropped connection, and the item it was about to
    /// delete again no longer matches what its walk listed (another kind, or
    /// another size): someone put a different file there meanwhile. The delete
    /// left it and stopped; everything it deleted before stays deleted.
    ///
    /// ❗ Only `delete/outage.rs`'s re-check builds it, from the listed kind and
    /// size against a fresh stat, ❌ never a guess: a delete has no rollback.
    ChangedWhileDisconnected {
        path: String,
        /// The volume whose connection dropped, named as it was when the
        /// delete stopped.
        volume_name: String,
    },
    /// A server's reply on a signed session carried a bad or missing signature, so Cmdr refused
    /// it and stopped (`VolumeError::SignatureInvalid`, SMB-only today). Its own variant so the
    /// stopped state can say so: it's a possible sign of tampering between the Mac and the
    /// server (or a broken network device), ❌ never a blip to retry. `message` is the backend's
    /// diagnostic, for the technical details only.
    ReplySignatureRefused {
        path: String,
        message: cmdr_fs::error_detail::ErrorDetail,
    },
    /// "Always require SMB encryption" is on, and a share this transfer reads or writes can't
    /// encrypt its connection, so Cmdr sent nothing over it (`VolumeError::EncryptionRequired`,
    /// SMB-only). Its own variant so the stopped state names the setting: the same server gives
    /// the same answer until it or the setting changes, so it's ❌ never a blip to retry.
    SmbEncryptionRequired {
        path: String,
    },
    /// A share this transfer touches: its server didn't confirm the security settings it agreed
    /// on, so the backend closed the connection (`VolumeError::NegotiationInvalid`, SMB-only). A
    /// misbehaving server or tampering; its own variant so the stopped state says so and offers
    /// ❌ no Retry. `message` is the backend's diagnostic, for the technical details only.
    SmbNegotiationInvalid {
        path: String,
        message: cmdr_fs::error_detail::ErrorDetail,
    },
    /// A share this transfer touches only accepts encrypted connections, and the connection agreed
    /// on no way to encrypt (`VolumeError::EncryptionUnavailable`, SMB-only). The server's own
    /// setting, so ❌ no Retry.
    SmbEncryptionUnavailable {
        path: String,
    },
    /// Couldn't read from the source.
    ReadError {
        path: String,
        message: cmdr_fs::error_detail::ErrorDetail,
    },
    /// Couldn't write to the destination.
    WriteError {
        path: String,
        message: cmdr_fs::error_detail::ErrorDetail,
    },
    /// Filename exceeds the destination filesystem's length limit.
    NameTooLong {
        path: String,
    },
    /// Filename contains characters not allowed at the destination.
    InvalidName {
        path: String,
        message: cmdr_fs::error_detail::ErrorDetail,
    },
    /// The file is in `STATUS_DELETE_PENDING` on the server: a delete was requested
    /// but at least one open handle is keeping it alive. Transient — clears when the
    /// last handle closes. SMB-only today.
    DeletePending {
        path: String,
    },
    /// Something else has the file open in a way that keeps this operation out
    /// (`VolumeError::FileInUse`: an SMB sharing violation, a WebDAV lock). The
    /// person closes it where it's open, then retries. An expected refusal, so it
    /// logs at warn (`is_expected_refusal`). From SMB, WebDAV's `423 Locked`, and a
    /// local Windows sharing violation (`file_system/volume/DETAILS.md` § "File in use").
    FileInUse {
        path: String,
    },
    /// The source file is archived in cold storage (S3 Glacier Flexible
    /// Retrieval or Deep Archive) and can't be read until someone restores it.
    /// Not transient: a retry meets the same archived object.
    SourceInColdStorage {
        path: String,
    },
    /// A folder Cmdr was asked to delete still holds items under names no path
    /// can address (S3 keys like `p//x`), so it lists as empty yet can't go.
    /// Cmdr leaves those items alone: they're real, and only another tool can
    /// name them. Not transient: a retry meets the same keys.
    FolderHoldsUnlistedItems {
        path: String,
    },
    /// The destination can't promise to leave an existing file alone (a WebDAV server
    /// that won't move a file onto a free name, or moves it onto a taken one), so
    /// Cmdr put nothing at `path`. Not transient: the same server answers the same.
    NoOverwriteGuard {
        path: String,
    },
    /// A replace (a copy's or move's Overwrite, a folder move's merge, a compress onto
    /// an existing archive) met an item the OS can't tell from its source
    /// (`Sameness::Unknown`, no file id). They might be one, so it refused first.
    /// `path` is the destination. Not transient: a retry meets the same filesystem.
    CantTellIfSameFile {
        path: String,
    },
    /// The source changed while the operation read it (an S3 server-side copy
    /// saw it replaced, its stream delivered more or fewer bytes than its
    /// declared length, or a compress met a shorter file than it planned or another one), so
    /// nothing landed that could mix two versions or miss a part. A move left
    /// the source in place. A retry reads the version that's there now.
    SourceChanged {
        path: String,
    },
    /// One or more files exceed the destination filesystem's per-file size
    /// limit (FAT32's 4 GiB cap). Detected during the pre-copy scan, before any
    /// bytes are written, so the whole operation is blocked all-or-nothing
    /// rather than failing partway through.
    FilesTooLargeForFilesystem {
        /// The destination filesystem, so the message can name it ("FAT32").
        filesystem: cmdr_fs::filesystem_kind::FilesystemKind,
        /// The per-file ceiling in bytes (FAT32: 4 GiB − 1).
        max_size: u64,
        /// Up to 10 offending files (name + size), largest first.
        files: Vec<OversizedFile>,
        /// Total number of offending files (may exceed `files.len()`).
        total_count: usize,
    },
    /// Reading a copy/move source needs a password: the source is inside an
    /// encrypted archive or a locked restic repo. `container` says which one
    /// asked, so the FE words the prompt and picks its unlock flow from it (a 7z
    /// inside a restic snapshot is an archive, though its path runs through the
    /// repo). `wrong_attempt` is `true` when the stored password was rejected (so
    /// the FE re-prompts rather than prompting fresh). The FE supplies the
    /// password via `unlock_container` and retries the operation.
    ArchiveNeedsPassword {
        path: String,
        container: cmdr_fs::volume::LockedContainer,
        wrong_attempt: bool,
    },
    /// Reading a copy/move source needs a part of a multi-part archive (a RAR
    /// set's `name.part2.rar`) that isn't beside the first part. `part` is the
    /// missing part's file name, which the FE names so the person knows what
    /// to bring back; `path` is the source file being read. Retrying helps
    /// once the part is back.
    ArchiveMissingPart {
        path: String,
        part: String,
    },
    /// Reading a copy/move source out of an archive hit damaged data: the entry's
    /// compressed bytes don't decode, or the archive's structure doesn't parse
    /// (`VolumeError::ArchiveDamaged`). `path` is the entry being read; `message`
    /// is what the decoder said, for the technical details. ❌ No Retry: reading
    /// again decodes the same bytes. An expected refusal, so no auto-sent report
    /// (cmdr-reports#142).
    ArchiveEntryDamaged {
        path: String,
        message: cmdr_fs::error_detail::ErrorDetail,
    },
    /// Reading a copy/move source needs an archive that's past what Cmdr spends on
    /// one: too many items, or too much memory to read
    /// (`VolumeError::ArchiveTooLarge`). The archive may be fine, and another app may
    /// open it. `path` is the source being read; `message` is which limit it met, for
    /// the technical details. ❌ No Retry: the same archive meets the same limit.
    ArchiveTooLarge {
        path: String,
        message: cmdr_fs::error_detail::ErrorDetail,
    },
    /// The same for `path`, an archive packed inside another one, which Cmdr unpacks
    /// to a local copy before it can read it: it's bigger than the room set aside for
    /// that (`VolumeError::NestedArchiveTooLarge`). Copying it out first is the fix.
    NestedArchiveTooLarge {
        path: String,
    },
    /// A cross-volume Overwrite wrote the new file completely, then couldn't give
    /// it the destination's name, and the destination it was replacing is
    /// already gone (the safe-replace deletes it between the last byte and the
    /// rename). The new data is intact at `kept_at`, under a ` (recovered)` name.
    ///
    /// ❗ `kept_at` is the whole point of the variant: it is the only place the
    /// user's new file exists, and a message that doesn't name it leaves them
    /// hunting. Typed so nothing has to parse it back out of prose.
    NewDataKeptAt {
        /// The name the file was meant to take.
        path: String,
        /// Where the complete new data is right now.
        kept_at: String,
        /// What the destination said when the rename was refused.
        message: cmdr_fs::error_detail::ErrorDetail,
    },
    /// A replace refused before it cleared anything: Cmdr couldn't confirm its
    /// note of the landing on disk (the in-flight ledger's writer is gone, or
    /// the log refused the line), and without it a crash after the clearing
    /// delete would leave the only copy of the new bytes on a temp nothing
    /// protects. Whatever held `path` is still there, and the temp is gone.
    ///
    /// ❗ Its own variant, ❌ never an `IoError` with prose: the dialog tells the
    /// user the file was left alone, and the backend carries no sentence.
    LandingNotRecorded {
        /// The name the new file was meant to take, still holding what was there.
        path: String,
    },
    /// The operation failed, and a replacement had already moved one of the
    /// user's entries off its name: a folder replacing a file took the name, so
    /// the file it displaced is beside it under a ` (recovered)` name rather
    /// than being thrown away with the aside; or a swap or publish set the
    /// original aside and the destination stopped answering before it could
    /// go back, so it waits at its `.cmdr-temp-*` aside, recorded for the
    /// drive's return, whose sweep puts it back (`kept_at` is that aside).
    /// Each original's `reason` says which, set where it was kept.
    ///
    /// ❗ `recovered` is the whole point of the variant, and it is never empty:
    /// nothing else in the app tells the user their file changed names. `cause`
    /// carries what actually failed, so the dialog keeps that error's own advice
    /// (a full disk still says "free up space") instead of flattening every
    /// failure into one sentence.
    OriginalsKeptAside {
        cause: Box<WriteOperationError>,
        recovered: Vec<RecoveredOriginal>,
    },
    /// A cross-volume move whose copy landed COMPLETELY and whose original could
    /// not be removed. Nothing is lost and nothing is broken: the item now exists
    /// at both ends.
    ///
    /// ❗ Its own variant, never a flag on the refusal, because the fact the user
    /// needs is different in kind: "the move failed" makes them conclude nothing
    /// happened, and the next attempt then walks into a conflict with the copy
    /// that did land (cmdr-reports#17). The way out is theirs: remove the
    /// original, or fix what refused and remove it. `cause` is what refused the
    /// delete (a locked file, a busy one, a read-only source, an SMB
    /// `DeletePending`), so its own advice survives, the same shape as
    /// [`OriginalsKeptAside`](Self::OriginalsKeptAside).
    SourceNotRemoved {
        /// The original that stayed. For a folder, the item inside it that
        /// refused to go.
        path: String,
        /// Where the complete copy is.
        landed_at: String,
        cause: Box<WriteOperationError>,
    },
    /// A delete took everything it could, and the folder at `path` is still there: the first one
    /// that wouldn't go, the deepest where several do. The rest of the delete ran to its end before
    /// this was reported, which is what the message has to say beside why the folder stayed.
    FolderStayed {
        path: String,
        /// The folder isn't empty: something arrived in it after the delete looked. Otherwise
        /// `cause` says why, and keeps its own advice.
        holds_items: bool,
        cause: Box<WriteOperationError>,
    },
    /// The operation failed, and on its way to stopping it kept new files the
    /// person has to know about: complete files waiting for their names until
    /// the destination is back, or ones saved under a ` (recovered)` name
    /// because they couldn't take their own. Without it, someone finds their
    /// original gone and a scratch or ` (recovered)` file beside it with no word
    /// about it.
    ///
    /// ❗ `kept` is never empty and holds only the fates with new data in them
    /// (`StagedLeftoverFate::holds_new_data`). `cause` is what actually failed,
    /// so its own advice survives, the same shape as
    /// [`OriginalsKeptAside`](Self::OriginalsKeptAside).
    NewFilesKept {
        cause: Box<WriteOperationError>,
        kept: Vec<StagedLeftovers>,
    },
    /// The OS refused to move items to the Trash.
    ///
    /// Separate from [`IoError`](Self::IoError) because the REASON decides what the
    /// dialog can offer, and a reason has to survive the trip as a value. As an
    /// `IoError` it arrived as one sentence macOS had written, which left the dialog
    /// with nothing to say beyond "try again" — useless advice for a refusal that
    /// retrying cannot change.
    TrashRefused {
        /// How many top-level items it refused, so the message can be plural-correct
        /// without counting the sentences in `message`.
        item_count: usize,
        /// Why, classified at the OS boundary.
        reason: TrashRefusalKind,
        /// The OS's error codes behind the refusals, each distinct chain once
        /// (`NSCocoaErrorDomain 513 < NSOSStatusErrorDomain -5000`); `None` where the
        /// platform gives none. ❗ Its own field, AHEAD of `message`: a report caps a
        /// `detail=` value at 200 chars, and riding at the end of `message` behind a
        /// path and the OS's sentence, the codes never made the cut (cmdr-reports#121).
        #[serde(default)]
        codes: Option<String>,
        /// The OS's own words, for the technical-details disclosure ONLY.
        message: cmdr_fs::error_detail::ErrorDetail,
        /// Every reason with its own count, `reason` first: a mixed batch says each one.
        #[serde(default)]
        by_reason: Vec<TrashRefusedReason>,
        /// At least one refused item is online-only (`SF_DATALESS`): its contents
        /// live on the provider's servers, which is the actual reason the trash
        /// wouldn't take it.
        ///
        /// ❗ It suppresses the "grant Full Disk Access" paragraph. An evicted
        /// file refuses as `NSError` 513 as readily as 3328 (`delete/cloud_trash.rs`),
        /// so the reason alone can't tell the two apart, and sending someone to
        /// System Settings for a permission that would change nothing is a wrong
        /// answer. Read at refusal time, when the item is still there to stat.
        #[serde(default)]
        online_only: bool,
        /// The refused items Finder may still take (`CloudDriveRefused` ones, from a
        /// batch that didn't ask Finder yet), as wire paths. The dialog's "Ask Finder
        /// to delete" trashes exactly these, so it never retries an item that's gone.
        #[serde(default)]
        finder_may_trash: Vec<String>,
    },
    /// Catch-all for genuinely unexpected IO errors.
    IoError {
        path: String,
        message: cmdr_fs::error_detail::ErrorDetail,
    },
}

/// The path of the item an in-flight failure happened on, from the variants
/// that carry one: `&String` from a shared borrow, `&mut String` from a unique
/// one. One list for [`WriteOperationError::item_path`] and
/// [`WriteOperationError::on_item_instead`], so they can't disagree on which
/// variants name an item.
macro_rules! item_path_of {
    ($error:expr) => {
        match $error {
            WriteOperationError::IoError { path, .. }
            | WriteOperationError::ReadError { path, .. }
            | WriteOperationError::ArchiveEntryDamaged { path, .. }
            | WriteOperationError::WriteError { path, .. }
            | WriteOperationError::SourceNotFound { path }
            | WriteOperationError::SourceAlreadyAtDestination { path, .. }
            | WriteOperationError::DestinationNotFound { path }
            | WriteOperationError::DeviceDisconnected { path, .. }
            | WriteOperationError::PermissionDenied { path, .. }
            | WriteOperationError::DestinationFull { path }
            | WriteOperationError::ConnectionInterrupted { path }
            | WriteOperationError::LinkNeedsConsent { path, .. }
            | WriteOperationError::ServerConnectionLost { path, .. }
            | WriteOperationError::DirectConnectionOff { path, .. }
            | WriteOperationError::ChangedWhileDisconnected { path, .. }
            | WriteOperationError::ReplySignatureRefused { path, .. }
            | WriteOperationError::SmbEncryptionRequired { path }
            | WriteOperationError::SmbNegotiationInvalid { path, .. }
            | WriteOperationError::SmbEncryptionUnavailable { path }
            | WriteOperationError::FileLocked { path }
            | WriteOperationError::MoveNotConfirmed { path, .. }
            | WriteOperationError::NameTooLong { path }
            | WriteOperationError::InvalidName { path, .. }
            | WriteOperationError::DeletePending { path }
            | WriteOperationError::FileInUse { path }
            | WriteOperationError::SourceInColdStorage { path }
            | WriteOperationError::FolderHoldsUnlistedItems { path }
            | WriteOperationError::NoOverwriteGuard { path }
            | WriteOperationError::CantTellIfSameFile { path }
            | WriteOperationError::SourceChanged { path }
            | WriteOperationError::LandingNotRecorded { path }
            | WriteOperationError::LinksNotSupported { path }
            | WriteOperationError::LinksNeedDeveloperMode { path }
            | WriteOperationError::HoldsProtected { path }
            | WriteOperationError::LandsProtected { path }
            | WriteOperationError::SharesItsName { path }
            | WriteOperationError::ItemOutOfReach { path }
            | WriteOperationError::FolderStayed { path, .. }
            | WriteOperationError::NameOutOfReach { path }
            | WriteOperationError::FoldersMayBeLinks { path, .. }
            | WriteOperationError::LinkLeadsBack { path, .. }
            | WriteOperationError::LinkOnMount { path, .. }
            | WriteOperationError::LinkActsOnTarget { path }
            | WriteOperationError::SymlinkLoop { path } => Some(path),
            _ => None,
        }
    };
}

impl WriteOperationError {
    /// The same failure, naming the new files its stop kept (`leftovers`'
    /// groups whose fate holds new data) as [`NewFilesKept`](Self::NewFilesKept);
    /// untouched when there are none.
    #[must_use]
    pub fn with_new_files_kept(self, leftovers: &[StagedLeftovers]) -> Self {
        let kept: Vec<StagedLeftovers> = leftovers
            .iter()
            .filter(|group| group.fate.holds_new_data())
            .cloned()
            .collect();
        if kept.is_empty() {
            return self;
        }
        Self::NewFilesKept {
            cause: Box::new(self),
            kept,
        }
    }

    /// The item an in-flight failure happened ON, as its variant names it: the
    /// file or folder the operation was reading or writing when it stopped.
    ///
    /// `None` for a refusal raised before any I/O (no single item, or one that
    /// isn't a file), and for the variants whose payload is the point
    /// (`NewDataKeptAt`, `OriginalsKeptAside`, `SourceNotRemoved`, `NewFilesKept`): a caller
    /// that rewrites the error by its path would drop where the user's data
    /// is. ❌ Never read an item out of a message.
    pub fn item_path(&self) -> Option<&str> {
        item_path_of!(self).map(String::as_str)
    }

    /// The same failure, named on `to` when its item is `from` (untouched
    /// otherwise). For a staged write: its temp is a name the user never saw,
    /// so a failure there is about the file the temp was becoming (a local write's native path).
    #[must_use]
    pub fn on_item_instead(mut self, from: &std::path::Path, to: &std::path::Path) -> Self {
        if let Some(path) = item_path_of!(&mut self)
            && cmdr_fs::native_text::os_path(path) == from
        {
            *path = crate::wire_paths::engine_text(to);
        }
        self
    }

    /// The one way to build [`PermissionDenied`](Self::PermissionDenied).
    ///
    /// It derives `refusal` from `errno`, so no caller can ship a variant whose
    /// advice contradicts the errno it was built from. ❗ Except on a mounted network
    /// share, which has no scheme for [`refused_by`](Self::refused_by) to read: there
    /// the file server said no, whatever the errno, and Finder's Locked box or this
    /// Mac's folder permissions are the wrong advice. Costs a `statfs` (and a directory
    /// read on the share) on a refusal under `/Volumes`, and nothing elsewhere.
    pub fn permission_denied(
        path: String,
        message: impl Into<cmdr_fs::error_detail::ErrorDetail>,
        errno: Option<i32>,
        refused_folder: Option<String>,
        side: Option<PermissionSide>,
    ) -> Self {
        let native = cmdr_fs::app_path::AppPathBuf::from_text(&path).map(|app| app.native_if_any());
        let server_refused = matches!(native, Ok(Some(at)) if cmdr_fs::tcc_paths::mounted_share_refused(&at));
        Self::permission_denied_on(path, message, errno, refused_folder, side, server_refused)
    }

    /// [`permission_denied`](Self::permission_denied) with the mount's answer passed in,
    /// so a test needs no live share.
    fn permission_denied_on(
        path: String,
        message: impl Into<cmdr_fs::error_detail::ErrorDetail>,
        errno: Option<i32>,
        refused_folder: Option<String>,
        side: Option<PermissionSide>,
        server_refused: bool,
    ) -> Self {
        let (refusal, refused_folder) = if server_refused {
            // No folder: `access(W_OK)` only speaks for this Mac's view of a share.
            (PermissionRefusal::Server, None)
        } else {
            (PermissionRefusal::from_errno(errno), refused_folder)
        };
        Self::PermissionDenied {
            path,
            message: message.into(),
            errno,
            refusal,
            refused_folder,
            side,
        }
    }

    /// [`PermissionDenied`](Self::PermissionDenied) from a backend whose own scheme
    /// says who refused ([`cmdr_fs::volume::refuser_of_path`]). That beats the errno
    /// for advice: NFS's `EACCES` is the server's, and reading it as this Mac's folder
    /// permissions would send someone to Finder. The errno still rides for the details
    /// block. No folder: proving one takes `access(W_OK)`, which only speaks for
    /// local paths.
    pub fn refused_by(
        path: String,
        message: impl Into<cmdr_fs::error_detail::ErrorDetail>,
        errno: Option<i32>,
        refuser: cmdr_fs::volume::RemoteRefuser,
        side: Option<PermissionSide>,
    ) -> Self {
        Self::PermissionDenied {
            path,
            message: message.into(),
            errno,
            refusal: refuser.into(),
            refused_folder: None,
            side,
        }
    }
}

#[cfg(test)]
mod permission_denied_tests;
