/**
 * The write-operation vocabulary: operation types and phases, conflict policy,
 * start configuration, and the typed error union the error dialog words.
 * Re-exported from `#lib/file-explorer/types`, which stays the one import seam
 * for consumers.
 *
 * ❗ Imports only from the generated bindings, so the barrel's re-export can't
 * form an import cycle back into `file-explorer/`.
 */

import type {
  ArchiveNameRefusal,
  ArchiveReadLimit,
  AttributesUnavailable,
  BlockedDeleteSource,
  DiskImageFault,
  FilesystemKind,
  HomeFolderAction,
  HomeFolderRelation,
  ItemKinds,
  KeptAsideReason,
  LinkDoubt,
  LockedContainer,
  OsJunkFiles,
  MountedVolumeAction,
  NamedLeavesRefusal,
  SpaceShortfall,
  StagedLeftovers,
  TrashRefusalKind,
  TrashRefusedReason,
} from '#lib/ipc/bindings.js'

// ============================================================================
// Write operation types
// ============================================================================

/** Type of write operation. Mirrors the `WriteOperationType` enum in `bindings.ts`
 *  (the managed instant ops `rename` / `create_folder` / `create_file`, plus
 *  `archive_edit` — the zip mutation op — included). `tag` reaches the queue only as
 *  the reversal of a Finder-tag change; the change itself is instant. `sync` is one
 *  synchronize run (copies, deletes, trashes, and set-asides between two folders).
 *  `attributes` changes items' mode, macOS Locked and Hidden, or DOS attributes in place. `edit` saves
 *  a file edited in the person's own app back to its server, or undoes such an edit. */
export type WriteOperationType =
  | 'copy'
  | 'move'
  | 'delete'
  | 'trash'
  | 'rename'
  | 'create_folder'
  | 'create_file'
  | 'archive_edit'
  | 'compress'
  | 'tag'
  | 'sync'
  | 'attributes'
  | 'edit'

/** Transfer-style operations that share the progress UI. `archive_edit` (a zip
 *  temp+rename rewrite) reports progress like a transfer, so it rides this set.
 *  `compress` packs sources into a NEW zip with distinct backend identity and
 *  phase-specific source/output byte progress. `sync` is a synchronize run: it reports
 *  progress like a copy, over both folders. `attributes` changes items in place, items counted (folders
 *  included) and no bytes; so does `tag`, a tag rename across the files that carry it. */
export type TransferOperationType =
  | 'copy'
  | 'move'
  | 'delete'
  | 'trash'
  | 'archive_edit'
  | 'compress'
  | 'sync'
  | 'attributes'
  | 'tag'

/** The modes the transfer dialog sets up, and switches between. ❗ `extract` is one of the DIALOG's
 *  alone: what runs is a `copy` (`transfer/extract-types.ts::operationTypeFor`). */
export type DialogOperation = Extract<TransferOperationType, 'copy' | 'move' | 'compress'> | 'extract'

/**
 * The key a person pressed while the command behind a setup dialog waited, which the dialog confirms
 * on: Enter, or F2 to start in the background (`pane/file-operations/pending-press-keys.ts`).
 */
export type QueuedConfirmKey = 'Enter' | 'F2'

/** Phase of a write operation. */
export type WriteOperationPhase =
  | 'preparing'
  | 'scanning'
  | 'copying'
  | 'compressing'
  | 'finishing_compression'
  | 'transferring'
  | 'finishing_transfer'
  // Comparing the files a stopped move left in both places, in bytes, before it removes their originals.
  | 'comparing_both'
  | 'deleting'
  | 'trashing'
  | 'checking_originals'
  // Comparing a disk image with its own checksums before copying out of it, in bytes.
  | 'checking_source'
  | 'rolling_back'
  | 'flushing'
  | 'instant_change'
  | 'changing_attributes'

/** How to handle conflicts when destination files already exist. */
export type ConflictResolution = 'stop' | 'skip' | 'overwrite' | 'rename' | 'overwrite_smaller' | 'overwrite_older'

/** Configuration for write operations. */
export interface WriteOperationConfig {
  /** Explicit destination leaf for a single-item copy or move. */
  destinationName?: string
  /** Progress update interval in milliseconds (default: 200) */
  progressIntervalMs?: number
  /** How to handle conflicts */
  conflictResolution?: ConflictResolution
  /** If true, only scan and detect conflicts without executing the operation */
  dryRun?: boolean
  /** Preview scan ID to reuse cached scan results (from start_scan_preview) */
  previewId?: string | null
  /** Maximum number of conflicts to include in DryRunResult (default: 100) */
  maxConflictsToShow?: number
  /** Source filenames already known to conflict at the destination (from the pre-flight
   *  `scanVolumeForConflicts` call). When `conflictResolution` is `'skip'`, the backend
   *  bulk-skips these upfront so the progress bar reflects them immediately. Ignored
   *  for other resolution modes. */
  preKnownConflicts?: string[]
  /** What a copy does when the destination looks too small for it. */
  spaceShortfall?: SpaceShortfall
  /** The top-level sources split into files and folders, for the queue row's "2 folders and 1 file". */
  sourceKinds?: ItemKinds
  /** Whether the transfer leaves OS junk files (`cmdr_fs::os_junk_files`) out of its destination. */
  osJunkFiles?: OsJunkFiles
  /** Trash only: a cloud-drive item every in-process route refused may go through Finder
   *  (`../delete/ask-finder.ts`, cmdr-reports#164). */
  askFinderToTrash?: boolean
  /** Delete and trash: the id of the compress whose originals these are, so the ones that changed since
   *  it packed them stay. */
  packedBy?: string
  /** The person was told folders here may be links to other folders, and chose to go on. */
  acceptHiddenLinks?: boolean
}

/** Result of starting a write operation. */
export interface WriteOperationStartResult {
  /** Unique operation ID for tracking and cancellation */
  operationId: string
  /** Type of operation started */
  operationType: WriteOperationType
}

// The write-operations event payload types (`WriteProgressEvent`,
// `WriteCompleteEvent`, `WriteErrorEvent`, `WriteSourceItemsDoneEvent`,
// `WriteCancelledEvent`, `WriteSettledEvent`, `WriteConflictEvent`,
// `ScanProgressEvent`, `ConflictInfo`, `DryRunResult`) plus the scan-preview
// event payloads (`ScanPreviewProgressEvent` / `Complete` / `Error` /
// `Cancelled`) are now generated by tauri-specta. Import them from `#lib/tauri-commands`.

/** A file that exceeds the destination filesystem's per-file size limit. */
export interface OversizedFile {
  name: string
  size: number
}

/**
 * One entry an operation left under another name (`reason` says why): an original beside its name
 * under a ` (recovered)` one because a folder took it, or at its `.cmdr-temp-*` aside because the
 * share dropped mid-replace, or a part of a replacement a synchronize run made.
 */
export interface RecoveredOriginal {
  /** The name the file had, or has again (`replacementUnfinished`). */
  path: string
  /** Where its bytes are now. */
  keptAt: string
  /** Why it isn't at its name, which picks the dialog's copy. */
  reason: KeptAsideReason
}

/**
 * Which half of a transfer refused the write, for `read_only_device`.
 *
 * A read-only DESTINATION means "put it somewhere else"; a read-only SOURCE
 * means "you can copy out of here, you just can't move out of here". The
 * backend says which, so the frontend never guesses it from a path.
 */
export type ReadOnlySide = 'source' | 'destination'

/**
 * Which half of a transfer refused on permission grounds, for `permission_denied`.
 *
 * Copying OUT of a folder that refuses reads and copying INTO one that refuses
 * writes are different fixes. `null` when the refusing site couldn't tell (a
 * rename, whose errno names neither parent), and the copy stays per-operation.
 */
export type PermissionSide = 'source' | 'destination'

/**
 * Which half of a transfer a volume was, for `device_disconnected`.
 *
 * The backend is handed both volumes when the transfer starts and says which one
 * left; ❌ the frontend never works it out from a path.
 */
export type TransferRole = 'source' | 'destination'

/**
 * The volume that left the mount table while a transfer was running.
 *
 * ❗ Every field was captured when the transfer STARTED. A volume that vanishes
 * is gone from the volume list by the time this is rendered, so there is nothing
 * left to look its name up in. `counterpartName` is the OTHER volume: where the
 * files that made it are, or where the ones that didn't still sit.
 */
export interface DisconnectedSide {
  role: TransferRole
  volumeId: string
  volumeName: string
  counterpartName: string
}

/**
 * Why a destination folder takes no writes, for `destination_not_writable`. Only
 * what the backend can tell apart: a backend that can't tell read-only from a
 * missing permission (a phone over ADB) says `unexplained`, and the frontend ❌
 * never guesses one.
 */
export type UnwritableReason = 'readOnlyFilesystem' | 'noPermission' | 'unexplained'

/**
 * What a permission refusal's errno says about whether administrator rights could
 * change the answer, for `permission_denied`.
 *
 * `folderPermissions` (`EACCES`) is a folder an administrator could write to;
 * `systemProtected` (`EPERM`) is the OS itself refusing, where administrator
 * rights change nothing, so the advice has to be different. `unclassified` is a
 * backend that words its own refusals (MTP, SMB) or an errno outside the two.
 * `objectStoreAccount` is an S3 account refusing: its keys, or a provider that
 * paused it (a usage cap, a billing hold), which one answer covers. `phone` and
 * `server` are a phone or a connected server (a mounted share included) refusing,
 * whose advice can't mention this Mac. The backend derives it from the errno, the
 * path's scheme, and the mount, and the frontend ❌ never re-derives one.
 */
export type PermissionRefusal =
  | 'folderPermissions'
  | 'systemProtected'
  | 'unclassified'
  | 'objectStoreAccount'
  | 'phone'
  | 'server'

/** Error types for write operations (discriminated union). */
export type WriteOperationError =
  | { type: 'source_not_found'; path: string }
  // A same-volume move whose source is gone while `destination` (the item's would-be
  // path) already holds an entry: most likely an earlier move that landed unconfirmed.
  | { type: 'source_already_at_destination'; path: string; destination: string }
  | { type: 'destination_not_found'; path: string }
  // `path` is the FILE in the way, often a level above the folder the user picked.
  | { type: 'destination_not_a_folder'; path: string }
  | { type: 'source_not_connected'; path: string }
  | { type: 'destination_not_connected'; path: string }
  // The source's volume left the registry and nothing lists it any more (an unplugged phone).
  | { type: 'source_no_longer_connected'; path: string }
  | { type: 'destination_exists'; path: string }
  // `refusedFolder` is the folder the BACKEND proved refuses writes (it asked the
  // OS with `access(W_OK)` at the refusal); `null` means nothing could be proved,
  // and the copy falls back to its per-operation sentence. ❌ Never infer one from
  // `path`: a `rename(2)` needs both parents and the errno names neither.
  | {
      type: 'permission_denied'
      path: string
      message: string
      errno: number | null
      refusal: PermissionRefusal
      refusedFolder: string | null
      side: PermissionSide | null
    }
  // Measured before anything was written, so both sizes are real.
  | { type: 'insufficient_space'; required: number; available: number; volumeName: string | null }
  // The destination refused a write for lack of room or quota. Nothing was
  // measured, so there are no sizes to show.
  | { type: 'destination_full'; path: string }
  // A copy within one phone passes through this computer's disk, which has no room
  // for `path`. The phone may have plenty.
  | { type: 'no_room_on_this_computer'; path: string; required: number; available: number }
  | { type: 'destination_inside_source'; source: string; destination: string }
  // An item out of an archive would land on that archive itself (`archive` its
  // path on the same drive). Refused before anything is read or written.
  | { type: 'lands_on_its_own_archive'; source: string; archive: string }
  | { type: 'duplicate_source_names'; name: string; first: string; second: string }
  // The folder lists two items under this one name, and a lookup reaches one of
  // them whichever row was picked. Refused before anything is touched.
  | { type: 'shares_its_name'; path: string }
  // The folder lists the picked item, and no lookup finds it: it's there, and this
  // computer can't open it by its name. Nothing was touched.
  | { type: 'item_out_of_reach'; path: string }
  // The folder already holds an item under this name, stored in a form no lookup
  // reaches from here, so nothing can overwrite or delete it. Refused before
  // anything is written.
  | { type: 'name_out_of_reach'; path: string }
  // A transfer that named each item (an approved suggestion) can't honour those
  // names: `reason` says which rule, `path` the item, landing path, or destination
  // it's about. Refused before anything is admitted or written.
  | { type: 'named_leaves_refused'; path: string; reason: NamedLeavesRefusal }
  // The selection straddles a read-only view and the drive it sits on (a repo's
  // `Browse snapshots` beside the repo's files), and one transfer reads through
  // one volume. Refused before anything is read. `path` is the first item a
  // different volume serves than the first one.
  | { type: 'sources_span_volumes'; path: string }
  // A delete, an Overwrite, or a move onto another drive reached a folder a
  // drive or server is mounted on. Refused before anything is removed or
  // copied, as Finder does. `action` is what it would have done to the drive.
  | { type: 'mounted_volume_inside'; mountPoint: string; action: MountedVolumeAction }
  // A permanent delete that would have stopped partway at a folder we can't change.
  // Refused whole, before anything is removed. The counts are of selected items.
  | {
      type: 'folders_not_writable'
      path: string
      itemCount: number
      ownedByAnotherUser: number
      readOnly: number
      locked: number
      named: BlockedDeleteSource[]
    }
  // A delete, trash, move, or rename of the person's own home folder, or a folder
  // holding it. Refused before anything happens, whoever asked.
  | { type: 'home_folder'; path: string; relation: HomeFolderRelation; action: HomeFolderAction }
  // A fresh archive would hold an entry the archive reader hides: a macOS `..\x`
  // reads as `../x`. Refused from the plan, before anything is compressed.
  | { type: 'archive_entry_name_refused'; entry: string; reason: ArchiveNameRefusal }
  // Two entries of a fresh archive read back as one path (`a\b.txt` beside `a/b.txt`),
  // so one would hide the other. Refused from the plan.
  | { type: 'archive_entry_names_collide'; entry: string; other: string; archivePath: string }
  // A fresh archive would be past one of the limits Cmdr's own reader sets, so it
  // could be made but never opened here. Refused from the plan.
  | { type: 'archive_too_big_to_open'; limit: ArchiveReadLimit; max: number }
  // The zip being edited holds two entries under one name, and a rewrite would
  // drop the earlier one. Refused before anything is written.
  | { type: 'archive_duplicate_entry_name'; path: string; name: string | null }
  // The zip's object store can't give the edited one the same access. Refused
  // before anything is written.
  | { type: 'archive_access_would_change'; path: string }
  // The edit would have to keep a password-protected entry, which the rewrite
  // can't copy intact. Refused before anything is written.
  | { type: 'archive_encrypted_entry'; path: string; name: string }
  // The edit would leave an entry under a FILE entry of the zip, which every
  // reader drops. Refused before anything is written.
  | { type: 'archive_entry_under_file'; path: string; entry: string; file: string }
  // The zip doesn't list an item the edit was asked to change: it changed since
  // the pane listed it. Refused before anything is written.
  | { type: 'archive_entry_not_found'; path: string; name: string }
  | { type: 'archive_changed_meanwhile'; path: string }
  | { type: 'symlink_loop'; path: string }
  // A folder on a network share may be a link to another folder, and nobody can tell. Refused
  // before anything is removed; `why` says whether the person may go on. For `sameFolder`, `sameAs` is
  // the name of the folder beside `path` that's the same one.
  | {
      type: 'folders_may_be_links'
      path: string
      volumeId: string
      share: string
      why: LinkDoubt
      sameAs?: string | null
    }
  // A link on a mounted share leads back up its own path, and the mount can't remove it.
  | { type: 'link_leads_back'; path: string; leadsTo: string }
  // A picked or replaced link on a mounted share: through the mount, whatever is done to it lands on
  // what it leads to, so both stay. `why` says what keeps the direct connection from being used.
  | { type: 'link_on_mount'; path: string; volumeId: string; share: string; why: LinkDoubt }
  // A link its server acts through whoever asks, so only the server itself can change it.
  | { type: 'link_acts_on_target'; path: string }
  // The destination's file system can't hold a symlink the copy carries. The link
  // is made under a temp name first, so whatever held `path` is untouched.
  | { type: 'links_not_supported'; path: string }
  // Windows refused a symlink because Cmdr may not make one (no Developer Mode, not
  // elevated); the drive holds links. Staged like `links_not_supported`.
  | { type: 'links_need_developer_mode'; path: string }
  // An agent's move would carry this protected entry along whole (a rename can't leave it
  // behind). Refused before anything moved; only a person's yes carries it.
  | { type: 'holds_protected'; path: string }
  // An agent's move would land an entry in protected or autostart ground already there (or in
  // Cmdr's data) that the person's yes didn't cover. Refused before anything moved.
  | { type: 'lands_protected'; path: string }
  | { type: 'cancelled'; message: string }
  // `side` is null for a backend session that dropped (MTP, SMB), which has no
  // mount table behind it: the copy stays the volume-agnostic one.
  | { type: 'device_disconnected'; path: string; side: DisconnectedSide | null }
  // A move's closing flush couldn't prove the copied files were on disk, so every
  // original stayed where it was. `errno` is the OS's number, for the details block.
  | { type: 'move_not_confirmed'; path: string; errno: number | null; volumeName: string | null }
  | { type: 'read_only_device'; path: string; deviceName: string | null; side: ReadOnlySide }
  | { type: 'destination_not_writable'; path: string; reason: UnwritableReason }
  // A Change attributes start named an item where nothing can change; `reason` says why.
  | { type: 'attributes_unavailable'; path: string; reason: AttributesUnavailable }
  | { type: 'file_locked'; path: string }
  | { type: 'trash_not_supported'; path: string }
  | { type: 'connection_interrupted'; path: string }
  // The destination (an MTP device) took every byte and never confirmed it stored the
  // file, even after a wait that grows with its size. Not resent: the device is stuck.
  | { type: 'write_not_confirmed'; path: string }
  | { type: 'link_needs_consent'; path: string; server: string; target: string }
  // The connection to a SERVER (SMB, SFTP, WebDAV, S3) ended the operation, as the
  // backend's outage wait saw it: the connection is the cause, `path` (the file it was
  // on) only context. `gaveUpAfterSecs` is how long Cmdr waited, `null` when it didn't
  // wait this time (a sign-in needed, or a link that kept dropping). A phone or a
  // local drive never gets this one: it stays `device_disconnected`.
  | { type: 'server_connection_lost'; path: string; volumeName: string; gaveUpAfterSecs: number | null }
  // A delete waited out a dropped connection, and the item it was about to delete again
  // wasn't the one its walk listed (another kind or size): someone else's file. The delete
  // left it and stopped. Delete only.
  | { type: 'changed_while_disconnected'; path: string; volumeName: string }
  // A server reply on a signed session carried a bad or missing signature, so Cmdr refused
  // it and stopped. `message` is the backend's diagnostic, for the technical details only.
  | { type: 'reply_signature_refused'; path: string; message: string }
  // "Always require SMB encryption" is on, and a share this transfer touches can't encrypt
  // its connection, so Cmdr sent nothing over it. Not a blip: the same server answers the
  // same until it or the setting changes.
  | { type: 'smb_encryption_required'; path: string }
  // The person switched Cmdr's direct connection to a share this operation runs on off, so it
  // stopped, keeping what it had finished. It never carries on over the system mount by itself.
  | { type: 'direct_connection_off'; path: string; volumeName: string }
  // The share's server didn't confirm the security settings it agreed on, so Cmdr closed the
  // connection and stopped. `message` is the backend's diagnostic, for the technical details only.
  | { type: 'smb_negotiation_invalid'; path: string; message: string }
  // The share only accepts encrypted connections, and the connection agreed on no way to encrypt.
  | { type: 'smb_encryption_unavailable'; path: string }
  | { type: 'read_error'; path: string; message: string }
  // The source's drive couldn't read the file: a bad spot on it, or a drive that's dying. Only an
  // operation told to carry on past a failure tells it apart from `read_error` and `io_error`.
  | { type: 'source_damaged'; path: string; message: string }
  | { type: 'write_error'; path: string; message: string }
  | { type: 'name_too_long'; path: string }
  | { type: 'invalid_name'; path: string; message: string }
  | { type: 'delete_pending'; path: string }
  // Open somewhere else (an SMB sharing violation or lock conflict).
  | { type: 'file_in_use'; path: string }
  | { type: 'source_in_cold_storage'; path: string }
  // An S3 folder that lists empty but keeps keys no path can address (`p//x`).
  | { type: 'folder_holds_unlisted_items'; path: string }
  // A WebDAV server that can't promise to leave a taken name alone.
  | { type: 'no_overwrite_guard'; path: string }
  // An Overwrite onto a file the OS can't tell apart from its source.
  | { type: 'cant_tell_if_same_file'; path: string }
  | { type: 'source_changed'; path: string }
  | {
      type: 'files_too_large_for_filesystem'
      /** The destination filesystem, so the message can name it ("FAT32"). */
      filesystem: FilesystemKind
      maxSize: number
      files: OversizedFile[]
      totalCount: number
    }
  // A cross-volume overwrite wrote the new file completely, then couldn't give it
  // the destination's name, and the file it was replacing is already gone.
  // `keptAt` is where the complete new data actually is (a ` (recovered)` name),
  // and it is the only copy in existence, so the message has to name it.
  | { type: 'new_data_kept_at'; path: string; keptAt: string; message: string }
  // A replace refused before it cleared anything: Cmdr couldn't save its note
  // of the landing, so whatever held `path` is still there, untouched.
  | { type: 'landing_not_recorded'; path: string }
  // The copy stopped partway, and a folder that was replacing one of the user's
  // files keeps its name. Each `recovered` entry is a file that moved to a
  // ` (recovered)` sibling rather than being discarded with the folder's aside;
  // the list is never empty. `cause` is what actually stopped the copy, so its
  // own advice survives.
  | { type: 'originals_kept_aside'; cause: WriteOperationError; recovered: RecoveredOriginal[] }
  // A cross-volume move whose copy LANDED completely and whose original couldn't be
  // removed, so the item is now in both places and nothing is lost. `path` is the
  // original that stayed (for a folder, the item inside it that refused), `landedAt`
  // the complete copy, and `cause` what refused the delete, so its own advice survives.
  | { type: 'source_not_removed'; path: string; landedAt: string; cause: WriteOperationError }
  // A delete took everything it could and the folder at `path` is still there:
  // `holdsItems` when something is in it, else `cause` says why.
  | { type: 'folder_stayed'; path: string; holdsItems: boolean; cause: WriteOperationError }
  // The transfer failed, and on its way to stopping it kept new files the person
  // has to know about: complete files waiting for their names until the server is
  // back (`landsWhenBack`), or saved under a ` (recovered)` name because they
  // couldn't take their own (`rescued`). `kept` is never empty and holds only those
  // two fates. `cause` is what actually failed, so its own advice survives.
  | { type: 'new_files_kept'; cause: WriteOperationError; kept: StagedLeftovers[] }
  // The OS wouldn't take items to the Trash. Separate from `io_error` because the
  // REASON decides what the dialog can offer: as an `io_error` it arrived as one
  // sentence macOS had written, leaving nothing to say but "try again", which a
  // permission refusal cannot act on. `message` is technical detail only.
  // `onlineOnly` overrides the reason: an evicted cloud file refuses as 513
  // (`notPermitted`) as readily as 3328, so the reason can't tell the two apart,
  // and the Full Disk Access offer must not attach to one. See
  // `crates/cmdr-operations/src/delete/cloud_trash.rs`.
  // `byReason` counts the items per reason, `reason` first, so a mixed batch says each one.
  // `codes` is the OS's error-code chains (`NSCocoaErrorDomain 513 < …`), for logs and the
  // technical details; `null` where the platform gives none. `finderMayTrash` is the refused
  // items Finder may still take (`../delete/ask-finder.ts`, cmdr-reports#164).
  | {
      type: 'trash_refused'
      itemCount: number
      reason: TrashRefusalKind
      codes?: string | null
      /** One refused item the file manager can still act on, for "Show in Finder". */
      showPath?: string | null
      message: string
      byReason?: TrashRefusedReason[]
      onlineOnly?: boolean
      finderMayTrash?: string[]
    }
  | { type: 'io_error'; path: string; message: string }
  // Reading a source inside a locked archive or restic repo; `container` says
  // which one asked. `wrongAttempt` is true when the stored password was
  // rejected. The FE intercepts this before the generic error dialog and prompts
  // for a password (then retries via `unlockContainer`).
  | { type: 'archive_needs_password'; path: string; container: LockedContainer; wrongAttempt: boolean }
  // Reading a source stored partly in a multi-part archive's later part (a RAR
  // set's `name.part2.rar`) that isn't beside the first; `part` names it.
  | { type: 'archive_missing_part'; path: string; part: string }
  // Reading a source out of an archive whose data is damaged (bytes that don't
  // decode, a structure that doesn't parse). `message` is what the decoder said.
  | { type: 'archive_entry_damaged'; path: string; message: string }
  // Reading a source out of a disk image that's locked, of a kind Cmdr doesn't read, or damaged.
  | { type: 'disk_image'; path: string; fault: DiskImageFault; message: string }
  // Reading a source out of an archive past what Cmdr spends on one. It may be
  // fine, so no fresh copy is needed. `message` says which limit it met.
  | { type: 'archive_too_large'; path: string; message: string }
  // The same for an archive inside another one (`path`), too big to unpack first.
  | { type: 'nested_archive_too_large'; path: string }
