/**
 * How a failed transfer shows: its category (the dialog's icon and tint) and whether running
 * it again can help. The words are `transfer-error-messages.ts`.
 */
import type { FriendlyError, WriteOperationError } from '#lib/file-explorer/types.js'
import type { TrashRefusalKind } from '#lib/ipc/bindings.js'

/** Drives the dialog's icon, container tint, and Retry-button visibility. */
export interface ErrorDisplayMeta {
  category: FriendlyError['category']
  retryHint: boolean
}

/**
 * Per-variant category + retryHint, mirrored verbatim from the values the Rust
 * write-error mapper assigned per `WriteOperationError` variant. The backend
 * ships only the typed variant; this is the FE side of that classification. The
 * dialog renders a Retry button when the category is `transient` or `retryHint`
 * is true. A `Record` keyed by every variant makes adding a variant a compile
 * error here, keeping the table exhaustive.
 *
 * `device_disconnected` keeps `retryHint: true` for the operation dialog (retry
 * the move/copy after reconnecting), unlike the listing path which shows no Retry.
 */
const errorDisplayMetaMap: Record<WriteOperationError['type'], ErrorDisplayMeta> = {
  cancelled: { category: 'transient', retryHint: true },
  connection_interrupted: { category: 'transient', retryHint: true },
  // No Retry: the device took the whole file and sat on it, so the same request
  // resends it to the same stuck device. The person looks on the device first.
  write_not_confirmed: { category: 'needs_action', retryHint: false },
  // Only a person's yes in a pane changes the answer, so the same request here can't.
  link_needs_consent: { category: 'needs_action', retryHint: false },
  // Retry: once the server is back, the same transfer picks up where the files
  // that already landed leave off. It needs the person to check the server first.
  server_connection_lost: { category: 'needs_action', retryHint: true },
  // No Retry: the delete stopped on purpose, at a file someone else put there. The
  // person looks first, then deletes again if they still want it gone.
  changed_while_disconnected: { category: 'needs_action', retryHint: false },
  delete_pending: { category: 'transient', retryHint: true },
  // Retry: the suggestion asks the person to close the file where it's open, and
  // once they have, the same request is the way out (cmdr-reports#110).
  file_in_use: { category: 'needs_action', retryHint: true },
  // No Retry: the file stays archived until someone restores it, which Cmdr
  // can't do yet, so the identical request can only meet it again.
  source_in_cold_storage: { category: 'needs_action', retryHint: false },
  folder_holds_unlisted_items: { category: 'needs_action', retryHint: false },
  // No Retry: the same server can promise no more the next time.
  no_overwrite_guard: { category: 'needs_action', retryHint: false },
  // No Retry: the same filesystem gives the same "can't tell" again.
  cant_tell_if_same_file: { category: 'needs_action', retryHint: false },
  // Retry: nothing was saved and the source is whole, so the same copy again
  // takes the version that's there now.
  source_changed: { category: 'transient', retryHint: true },
  device_disconnected: { category: 'needs_action', retryHint: true },
  // Retry: nothing is broken and nothing was lost. The originals are all where
  // they were, so running the same move again is exactly the way out.
  move_not_confirmed: { category: 'needs_action', retryHint: true },
  read_error: { category: 'serious', retryHint: true },
  source_damaged: { category: 'serious', retryHint: true },
  write_error: { category: 'serious', retryHint: true },
  io_error: { category: 'serious', retryHint: true },
  // No Retry. The two reasons that reach here in practice are permission-shaped, and
  // the identical request can only be refused the same way; offering Retry is what the
  // old `io_error` wording did, and it was the useless half of the dialog.
  trash_refused: { category: 'needs_action', retryHint: false },
  symlink_loop: { category: 'serious', retryHint: false },
  // No Retry: the same share answers the same. The ways out are the dialog's own buttons
  // (`TransferErrorDialog.svelte`).
  folders_may_be_links: { category: 'needs_action', retryHint: false },
  // Retry: the suggestion asks the person to remove the link on the server, and then the same
  // delete goes through.
  link_leads_back: { category: 'needs_action', retryHint: true },
  link_on_mount: { category: 'needs_action', retryHint: true },
  // Retry, for the same reason as `link_leads_back`.
  link_acts_on_target: { category: 'needs_action', retryHint: true },
  // No Retry: the same drive refuses the same link. The way out is another
  // destination, or leaving the link out.
  links_not_supported: { category: 'needs_action', retryHint: false },
  // No Retry: the same refusal until Developer Mode is on, which the suggestion says.
  links_need_developer_mode: { category: 'needs_action', retryHint: false },
  // No Retry: the same move carries the same private item. The way out is the person's
  // own move, or their yes to the agent's.
  holds_protected: { category: 'needs_action', retryHint: false },
  // No Retry, for the same reason: the same move lands in the same place.
  lands_protected: { category: 'needs_action', retryHint: false },
  // No Retry: the same name reaches the same file. The way out is a direct connection, or a
  // rename on the server.
  shares_its_name: { category: 'needs_action', retryHint: false },
  // No Retry, for the same reason: no lookup finds it the next time either.
  item_out_of_reach: { category: 'needs_action', retryHint: false },
  // No Retry: the item in the way stays out of reach until the person connects directly.
  name_out_of_reach: { category: 'needs_action', retryHint: false },
  source_not_found: { category: 'needs_action', retryHint: false },
  // No Retry: there's nothing left to move, and the identical request meets the same.
  source_already_at_destination: { category: 'needs_action', retryHint: false },
  // No Retry: the folder is missing, so the identical request can only fail
  // again. The way out is picking another destination or restoring the folder.
  destination_not_found: { category: 'needs_action', retryHint: false },
  // No Retry: the file is still in the way, so the identical request can only
  // meet it again. The way out is another destination, or moving the file.
  destination_not_a_folder: { category: 'needs_action', retryHint: false },
  // No Retry: the same request refuses again until the phone or server is
  // opened in a pane, which is what the suggestion asks for.
  source_not_connected: { category: 'needs_action', retryHint: false },
  destination_not_connected: { category: 'needs_action', retryHint: false },
  // No Retry: the same request refuses again until the phone or server is back.
  source_no_longer_connected: { category: 'needs_action', retryHint: false },
  destination_exists: { category: 'needs_action', retryHint: false },
  permission_denied: { category: 'needs_action', retryHint: false },
  // Retry: the suggestion asks the person to free up some space, and once they have, the
  // same copy is the way out. A Retry of a refused copy asks about space again; one of a copy
  // started with Copy anyway keeps going ahead (`DETAILS.md` § Copy anyway).
  insufficient_space: { category: 'needs_action', retryHint: true },
  destination_full: { category: 'needs_action', retryHint: true },
  // This computer's disk, which a person can make room on.
  no_room_on_this_computer: { category: 'needs_action', retryHint: true },
  // No Retry: the same reply would be refused again, and the backend never retries it either.
  // The way out is reconnecting, which the suggestion says.
  reply_signature_refused: { category: 'needs_action', retryHint: false },
  // No Retry: the server answers the same until it or the setting changes (#966).
  smb_encryption_required: { category: 'needs_action', retryHint: false },
  direct_connection_off: { category: 'needs_action', retryHint: true },
  // No Retry: the same server answers the same (#1000).
  smb_negotiation_invalid: { category: 'needs_action', retryHint: false },
  smb_encryption_unavailable: { category: 'needs_action', retryHint: false },
  destination_inside_source: { category: 'needs_action', retryHint: false },
  // No Retry: the same destination is refused again. The way out is another folder.
  lands_on_its_own_archive: { category: 'needs_action', retryHint: false },
  // No Retry: the same selection can only be refused again. The way out is
  // picking one of the two, or transferring them one at a time.
  duplicate_source_names: { category: 'needs_action', retryHint: false },
  // No Retry: the same names are refused again. The way out is other names, or
  // another destination, which the suggestion says.
  named_leaves_refused: { category: 'needs_action', retryHint: false },
  // No Retry: the same selection still straddles the view. The way out is two
  // transfers, which the suggestion says.
  sources_span_volumes: { category: 'needs_action', retryHint: false },
  // No Retry: the drive is still mounted there, so the same request refuses
  // again. The way out is ejecting it, which the suggestion says.
  mounted_volume_inside: { category: 'needs_action', retryHint: false },
  // No Retry: the folder's permissions have to change first.
  folders_not_writable: { category: 'needs_action', retryHint: false },
  // No Retry: the home folder stays where it is, so the same request refuses again.
  home_folder: { category: 'needs_action', retryHint: false },
  // No Retry: the same name is refused again. The way out is renaming the file
  // or leaving it out of the selection.
  archive_entry_name_refused: { category: 'needs_action', retryHint: false },
  // No Retry, for the same reason: one of the two has to be renamed or left out.
  archive_entry_names_collide: { category: 'needs_action', retryHint: false },
  // No Retry: the same selection is as big again. The way out is splitting it.
  archive_too_big_to_open: { category: 'needs_action', retryHint: false },
  // No Retry: the zip still holds both entries. The way out is renaming one
  // in a tool that shows both.
  archive_duplicate_entry_name: { category: 'needs_action', retryHint: false },
  archive_access_would_change: { category: 'needs_action', retryHint: false },
  // No Retry: the same edit keeps the same protected entry.
  archive_encrypted_entry: { category: 'needs_action', retryHint: false },
  // No Retry: the same edit lands the same entry under the same file.
  archive_entry_under_file: { category: 'needs_action', retryHint: false },
  // No Retry: the same edit names the same missing item. The pane has read the
  // zip again by now, so the way out is picking from what it shows.
  archive_entry_not_found: { category: 'needs_action', retryHint: false },
  // No Retry: what the person wanted was decided on another zip, so they look at this one first.
  archive_changed_meanwhile: { category: 'needs_action', retryHint: false },
  read_only_device: { category: 'needs_action', retryHint: false },
  // No Retry: the same folder refuses again. The way out is another destination.
  destination_not_writable: { category: 'needs_action', retryHint: false },
  // No Retry: the same filesystem keeps no attributes the next time either.
  attributes_unavailable: { category: 'needs_action', retryHint: false },
  file_locked: { category: 'needs_action', retryHint: false },
  trash_not_supported: { category: 'needs_action', retryHint: false },
  name_too_long: { category: 'needs_action', retryHint: false },
  invalid_name: { category: 'needs_action', retryHint: false },
  files_too_large_for_filesystem: { category: 'needs_action', retryHint: false },
  // No Retry: nothing is broken to retry. The new file is written and complete,
  // it is just under a different name, and the one move left is the user's
  // (renaming it), which the suggestion spells out.
  new_data_kept_at: { category: 'needs_action', retryHint: false },
  // Retry: nothing was touched (the file holding the name is as it was), so the
  // same request again is how the replace gets another go.
  landing_not_recorded: { category: 'needs_action', retryHint: true },
  // No Retry: the copy stopped for its own reason, and re-running it would land
  // on the folder that's already there. The move left is the user's, once
  // they've decided what to do with the folder.
  originals_kept_aside: { category: 'needs_action', retryHint: false },
  // No Retry: the copy already landed, so running the same move again walks
  // straight into a conflict with it. Nothing is broken; the one move left is
  // the user's (free the original and delete it), which the suggestion says.
  source_not_removed: { category: 'needs_action', retryHint: false },
  // No Retry when something is in the folder: it may be new, so the person looks first
  // (`getErrorDisplayMeta` answers with the CAUSE's for any other reason).
  folder_stayed: { category: 'needs_action', retryHint: false },
  // Never read: `getErrorDisplayMeta` answers with the CAUSE's, since what
  // stopped the transfer decides whether running it again helps. Here so the
  // map stays complete.
  new_files_kept: { category: 'needs_action', retryHint: false },
  // A password-protected archive source. The FE prompts for a password and
  // retries, so this classification is only the fallback if the prompt is
  // bypassed; retryHint stays on so the generic dialog still offers a retry.
  archive_needs_password: { category: 'needs_action', retryHint: true },
  // A multi-part archive's later part isn't beside the first: once the person
  // puts it back, running the copy again works.
  archive_missing_part: { category: 'needs_action', retryHint: true },
  // No Retry: reading the archive again decodes the same damaged bytes. A fresh
  // copy of the archive is the fix, which the suggestion spells out.
  archive_entry_damaged: { category: 'needs_action', retryHint: false },
  // No Retry: the same image says the same. Its own app, or a fresh copy, is the way on.
  disk_image: { category: 'needs_action', retryHint: false },
  // No Retry: the same archive meets the same limit. Another app, or copying the
  // inner one out first, is the way in.
  archive_too_large: { category: 'needs_action', retryHint: false },
  nested_archive_too_large: { category: 'needs_action', retryHint: false },
}

export function getErrorDisplayMeta(error: WriteOperationError): ErrorDisplayMeta {
  // The kept files don't change why it stopped, so the cause decides.
  if (error.type === 'new_files_kept') return getErrorDisplayMeta(error.cause)
  if (error.type === 'folder_stayed' && !error.holdsItems) return getErrorDisplayMeta(error.cause)
  if (error.type === 'trash_refused' && fixedElsewhere(error.reason)) return errorDisplayMetaMap.file_in_use
  return errorDisplayMetaMap[error.type]
}

/** Refusals with a fix made elsewhere, after which the same trash goes through, the same way out as
 *  `file_in_use`: closing the item in the app that holds it, raising the bin's limit, emptying a
 *  damaged bin, or turning on a folder's write access. */
function fixedElsewhere(reason: TrashRefusalKind): boolean {
  return reason === 'inUse' || reason === 'pastBinLimit' || reason === 'binRefused' || reason === 'folderReadOnly'
}

/**
 * Whether a failure is worth a Retry: a `transient` kind always, any other only
 * with its explicit `retryHint`. The ONE rule, shared by the error dialog's
 * Retry and a failed queue row's, so the two never disagree about the same
 * failure.
 */
export function offersRetry(error: WriteOperationError): boolean {
  const meta = getErrorDisplayMeta(error)
  return meta.category === 'transient' || meta.retryHint
}

/**
 * Whether the rest of a move that stopped for `error` compares the files in both places, as the backend's
 * `brought_before.rs::landed_whole` decides it: ❗ after a pulled drive nobody vouches for what landed, so both stay.
 */
export function finishesBothPlaces(error: WriteOperationError): boolean {
  switch (error.type) {
    case 'device_disconnected':
    case 'move_not_confirmed':
    case 'write_not_confirmed':
      return false
    case 'new_files_kept':
    case 'originals_kept_aside':
      return finishesBothPlaces(error.cause)
    default:
      return true
  }
}

/**
 * Reasons whose cure is outside the app: once the person put the folder back, the same job goes through. A queue
 * row, still there by then, offers Retry, and so does the error dialog of a job that had got anywhere ("Copy the
 * rest": closing it drops the row). ❌ Not the dialog of one that did nothing: that would only meet the same
 * missing folder.
 */
export function isCuredOutside(error: WriteOperationError): boolean {
  return error.type === 'destination_not_found' || error.type === 'destination_not_a_folder'
}

/**
 * Whether a copy or move stopped because a right was missing, as the backend's `brought_before.rs::is_a_missing_right`
 * decides it: ❗ also where only the original wouldn't go, so the file is in both places. The person can change that,
 * so its rest is worth offering. ❌ Not a plain Retry: before anything went, the same request meets the same refusal.
 */
export function isMissingRight(error: WriteOperationError): boolean {
  switch (error.type) {
    case 'permission_denied':
      return true
    case 'source_not_removed':
    case 'new_files_kept':
      return isMissingRight(error.cause)
    default:
      return false
  }
}
