/**
 * User-friendly error message generation for transfer (copy/move) operations.
 * Extracted from TransferErrorDialog.svelte for testability.
 *
 * Error classification happens on the backend: each WriteOperationError variant
 * carries structured data, so the frontend just maps variant → user-facing text.
 * No string parsing needed.
 *
 * The literal English lives in the `errors.write.*` message catalog and is pulled
 * via `getMessage()` (a RAW catalog lookup, never ICU `t()`): these strings carry
 * interpolated paths/sizes/HTML escaping and bypass ICU's brace/apostrophe
 * grammar (so the catalog values use normal apostrophes, not doubled). This
 * file keeps the COMPOSITION (escaping, size colorizing, platform branches)
 * and selects per-operation message variants by key suffix
 * (`<field>.${operationType}`), so each language phrases each operation
 * naturally. See `#lib/intl`'s docs.
 */
import type {
  WriteOperationError,
  TransferOperationType,
  FriendlyError,
  PermissionRefusal,
} from '#lib/file-explorer/types.js'
import type {
  HomeFolderAction,
  HomeFolderRelation,
  MountedVolumeAction,
  StagedLeftovers,
  TrashRefusalKind,
  TrashRefusedReason,
} from '#lib/ipc/bindings.js'
import { fdaIsMissing } from '#lib/onboarding/fda-status.svelte.js'
import type { ProgressAtStop } from '#lib/tauri-commands/index.js'
import { forOperation, isWorded, titleForOperation, w, type FriendlyErrorMessage } from './transfer-error-catalog'
import { tString } from '#lib/intl/messages.svelte.js'
import { volumeGoneMessage } from './transfer-error-volume-gone'
import { keptAsideSentences, offTheirNames, replacementSentences } from './kept-aside-sentences'
import { formatInteger } from '#lib/intl/number-format.js'
import { joinSentences } from '#lib/intl/sentence-join.js'
import { lastName } from '#lib/path/grammar.js'
import { hasCapability } from '#lib/platform/index.js'
import { shortcutAsText } from '#lib/shortcuts/reactive-shortcuts.svelte.js'
import { colorizeSize } from '#lib/file-explorer/selection/selection-info-utils.js'
import { escapeHtml } from '#lib/tooltip/tooltip.js'
import { pathHtml } from './path-html.js'
import { withoutEscapes } from '#lib/path/escape.js'
import { formatByteSizeTiered } from '#lib/units/index.js'
import { archiveEditMessage } from './archive-edit-error-messages.js'

/** Simple error messages that only depend on the operation, not on error-specific fields. */
const simpleMessageFactories: Partial<
  Record<WriteOperationError['type'], (op: TransferOperationType) => FriendlyErrorMessage>
> = {
  source_not_found: (op) => ({
    title: w('sourceNotFound.title'),
    message: forOperation('sourceNotFound.message', op),
    suggestion: w('sourceNotFound.suggestion'),
  }),
  destination_exists: () => ({
    title: w('destinationExists.title'),
    message: w('destinationExists.message'),
    suggestion: w('destinationExists.suggestion'),
  }),
  // The destination folder is gone, so nothing was written. Deliberately worded
  // nothing like `source_not_found`: the two used to share that variant, and
  // telling someone their source file vanished when it's sitting untouched is
  // the one wrong answer that starts a data-loss panic. Copy, move, and compress
  // reach it with a sentence of their own (delete/trash have no destination).
  destination_not_found: (op) => ({
    title: w('destinationNotFound.title'),
    message: forOperation('destinationNotFound.message', op),
    suggestion: w('destinationNotFound.suggestion'),
  }),
  // A phone or saved server nobody has connected yet, refused before anything
  // was read or written. ❌ Never worded as a disconnect: nothing dropped. The
  // sentence names the half that isn't connected, and holds for every operation
  // that reaches it (a source for copy, move, and delete; a destination for copy,
  // move, and compress), so it doesn't vary by `op`.
  source_not_connected: () => ({
    title: w('notConnected.title'),
    message: w('notConnected.message.source'),
    suggestion: w('notConnected.suggestion'),
  }),
  destination_not_connected: () => ({
    title: w('notConnected.title'),
    message: w('notConnected.message.destination'),
    suggestion: w('notConnected.suggestion'),
  }),
  // A source whose volume left and that nothing lists any more: a USB drive unplugged
  // under a pane, a phone under a search-results one. With the volume gone, nothing says
  // which it was, so the words fit a drive, a phone, and a server. ❌ Never the "not connected yet" sentence, whose
  // advice points at a volume-switcher row that isn't there.
  source_no_longer_connected: () => ({
    title: w('noLongerConnected.title'),
    message: w('noLongerConnected.message'),
    suggestion: w('noLongerConnected.suggestion'),
  }),
  // Only what writes to a destination reaches this (never delete or trash). A move and a
  // compress have their own words; whatever else is a copy into the folder itself.
  destination_inside_source: (op) => {
    const verb = op === 'move' || op === 'compress' ? op : 'copy'
    return {
      title: w(`destinationInsideSource.title.${verb}`),
      message: w(`destinationInsideSource.message.${verb}`),
      suggestion: w(`destinationInsideSource.suggestion.${verb}`),
    }
  },
  symlink_loop: () => ({
    title: w('symlinkLoop.title'),
    message: w('symlinkLoop.message'),
    suggestion: w('symlinkLoop.suggestion'),
  }),
  cancelled: (op) => ({
    title: isWorded(op)
      ? w(`cancelled.title.${op}`)
      : tString('fileOperations.transferProgress.canceledAlertTitle', { type: op }),
    message: forOperation('cancelled.message', op),
    suggestion: w('cancelled.suggestion'),
  }),
  trash_not_supported: () => {
    const deletePermanentlyKey = liveShortcut('file.deletePermanently')
    return {
      title: w('trashNotSupported.title'),
      message: w('trashNotSupported.message'),
      suggestion:
        deletePermanentlyKey === undefined
          ? w('trashNotSupported.suggestionWithoutKey')
          : w('trashNotSupported.suggestion', { deletePermanentlyKey }),
    }
  },
  connection_interrupted: () => ({
    title: w('connectionInterrupted.title'),
    message: w('connectionInterrupted.message'),
    suggestion: w('connectionInterrupted.suggestion'),
  }),
  write_not_confirmed: () => ({
    title: w('writeNotConfirmed.title'),
    message: w('writeNotConfirmed.message'),
    suggestion: w('writeNotConfirmed.suggestion'),
  }),
  // A server reply refused for its signature (#457). The person also hears about the server in
  // a security notice (`#lib/security-notices`); this is the transfer's own stopped reason.
  reply_signature_refused: () => ({
    title: w('replySignatureRefused.title'),
    message: w('replySignatureRefused.message'),
    suggestion: w('replySignatureRefused.suggestion'),
  }),
  // "Always require SMB encryption" is on, and a share this transfer touches can't encrypt (#966).
  smb_encryption_required: () => ({
    title: w('smbEncryptionRequired.title'),
    message: w('smbEncryptionRequired.message'),
    suggestion: w('smbEncryptionRequired.suggestion'),
  }),
  // A share's server didn't confirm the negotiation, or its share only accepts encryption the
  // connection couldn't agree on (#1000).
  smb_negotiation_invalid: () => ({
    title: w('smbNegotiationInvalid.title'),
    message: w('smbNegotiationInvalid.message'),
    suggestion: w('smbNegotiationInvalid.suggestion'),
  }),
  smb_encryption_unavailable: () => ({
    title: w('smbEncryptionUnavailable.title'),
    message: w('smbEncryptionUnavailable.message'),
    suggestion: w('smbEncryptionUnavailable.suggestion'),
  }),
  // The destination refused a write for lack of room or quota. Nothing measured
  // it, so the copy names no sizes (a measured refusal is `insufficient_space`).
  destination_full: () => ({
    title: w('destinationFull.title'),
    message: w('destinationFull.message'),
    suggestion: w('destinationFull.suggestion'),
  }),
  read_error: (op) => ({
    title: titleForOperation('readError.title', op),
    message: w('readError.message'),
    suggestion: w('readError.suggestion'),
  }),
  write_error: (op) => ({
    title: titleForOperation('writeError.title', op),
    message: w('writeError.message'),
    suggestion: w('writeError.suggestion'),
  }),
  name_too_long: () => ({
    title: w('nameTooLong.title'),
    message: w('nameTooLong.message'),
    suggestion: w('nameTooLong.suggestion'),
  }),
  io_error: (op) => ({
    title: titleForOperation('ioError.title', op),
    message: forOperation('ioError.message', op),
    suggestion: w('ioError.suggestion'),
  }),
  file_locked: () => ({
    title: w('fileLocked.title'),
    message: w('fileLocked.message'),
    suggestion: w('fileLocked.suggestion'),
  }),
}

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
  write_error: { category: 'serious', retryHint: true },
  io_error: { category: 'serious', retryHint: true },
  // No Retry. The two reasons that reach here in practice are permission-shaped, and
  // the identical request can only be refused the same way; offering Retry is what the
  // old `io_error` wording did, and it was the useless half of the dialog.
  trash_refused: { category: 'needs_action', retryHint: false },
  symlink_loop: { category: 'serious', retryHint: false },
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
  // No Retry: the same edit keeps the same protected entry.
  archive_encrypted_entry: { category: 'needs_action', retryHint: false },
  // No Retry: the same edit lands the same entry under the same file.
  archive_entry_under_file: { category: 'needs_action', retryHint: false },
  // No Retry: the same edit names the same missing item. The pane has read the
  // zip again by now, so the way out is picking from what it shows.
  archive_entry_not_found: { category: 'needs_action', retryHint: false },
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

/** Windows' refusals with a fix made elsewhere, after which the same trash goes through, the same
 *  way out as `file_in_use`: closing the item in the app that holds it, raising the bin's limit,
 *  or emptying a damaged bin. */
function fixedElsewhere(reason: TrashRefusalKind): boolean {
  return reason === 'inUse' || reason === 'pastBinLimit' || reason === 'binRefused'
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
 * Builds the message for the too-large-for-filesystem error. Only FAT32 produces
 * it (the one common format with a hard 4 GiB per-file cap), so the prose names
 * FAT32 directly; the offending files are listed separately by
 * `FallbackErrorContent` from `error.files`. Split out to keep
 * `getUserFriendlyMessage` under the complexity ceiling.
 */
function tooLargeForFilesystemMessage(
  error: Extract<WriteOperationError, { type: 'files_too_large_for_filesystem' }>,
): FriendlyErrorMessage {
  const maxSize = colorizeSize(formatByteSizeTiered(error.maxSize))
  if (error.totalCount === 1) {
    const file = error.files[0]
    return {
      title: w('filesTooLargeForFilesystem.title.one'),
      message: w('filesTooLargeForFilesystem.message.one', {
        name: escapeHtml(file.name),
        size: colorizeSize(formatByteSizeTiered(file.size)),
        maxSize,
      }),
      suggestion: w('filesTooLargeForFilesystem.suggestion'),
    }
  }
  return {
    title: w('filesTooLargeForFilesystem.title.many'),
    message: w('filesTooLargeForFilesystem.message.many', {
      count: error.totalCount,
      maxSize,
    }),
    suggestion: w('filesTooLargeForFilesystem.suggestion'),
  }
}

/**
 * The read-only refusal, worded for the half that actually refused.
 *
 * A read-only DESTINATION means "put it somewhere else". A read-only SOURCE
 * means "you can copy out of here, you just can't move out of here", because a
 * move needs a delete the source will never do: a repo's virtual `.git` history,
 * or a tar/7z archive. Telling that second user to choose a different
 * destination would send them to fix the half that was fine.
 *
 * The backend states the side; ❌ never infer it from the path. Split out to
 * keep `getUserFriendlyMessage` under the complexity ceiling.
 */
function readOnlyMessage(error: Extract<WriteOperationError, { type: 'read_only_device' }>): FriendlyErrorMessage {
  const side = error.side === 'source' ? 'source' : 'destination'
  return {
    title: w(`readOnlyDevice.${side}.title`),
    message: w(`readOnlyDevice.${side}.message`, {
      deviceName: escapeHtml(error.deviceName ?? w(`readOnlyDevice.${side}.fallbackName`)),
    }),
    suggestion: w(`readOnlyDevice.${side}.suggestion`),
  }
}

/**
 * A refused write, worded for the folder that actually refused and the kind of
 * refusal it was.
 *
 * Two facts the backend proves and ❌ nothing here guesses. `refusedFolder` is a
 * folder it asked the OS about with `access(W_OK)` at the moment of the refusal;
 * when it's absent nothing could be proved, and the message falls back to the
 * per-operation sentence. `refusal` comes from the errno: `folderPermissions` is a
 * folder an administrator could write to, `systemProtected` is macOS itself saying
 * no, where administrator rights change nothing, and sending someone chasing
 * permissions for that is a wrong answer they'd act on.
 *
 * The `unclassified` arm keeps the older split, which is per-operation: a refused
 * delete points at the file itself (each OS in its own words, inside the one key),
 * and a refused copy at the destination.
 *
 * `side` is the third fact, also the backend's: a copy or move whose SOURCE refused
 * gets its own sentence, since "you don't have permission to copy files here"
 * points at the destination, the half that was fine. A move's source refusal is a
 * delete in all but name, so it takes the delete advice. Any other operation (a
 * compress that can't read a file) takes the neutral sentence, since its own is about
 * where it writes, with the source's advice.
 */
function permissionDeniedMessage(
  error: Extract<WriteOperationError, { type: 'permission_denied' }>,
  op: TransferOperationType,
  progress: ProgressAtStop | null,
): FriendlyErrorMessage {
  const sourceSide = error.side === 'source' && op !== 'delete' && op !== 'trash'
  const unnamed = sourceSide
    ? w(`permissionDenied.message.${op === 'move' ? 'sourceMove' : op === 'copy' ? 'sourceCopy' : 'other'}`)
    : forOperation('permissionDenied.message', op)
  const refused = error.refusedFolder
    ? w('permissionDenied.message.named', { folder: pathHtml(error.refusedFolder) })
    : unnamed
  return {
    title: w('permissionDenied.title'),
    message: joinSentences([refused, ...deletedSoFar(op, progress)]),
    suggestion: w(`permissionDenied.suggestion.${permissionSuggestionKey(error.refusal, op, sourceSide)}`),
  }
}

/**
 * A permanent delete the OS stopped partway can't be undone, so the dialog says what's already
 * gone (ERR-RB2XQ). Nothing when nothing was, or for any other operation.
 */
function deletedSoFar(op: TransferOperationType, progress: ProgressAtStop | null): string[] {
  if (op !== 'delete' || progress === null || progress.filesDone === 0) return []
  return [
    w('permissionDenied.deletedSoFar', {
      done: formatInteger(progress.filesDone),
      total: progress.filesTotal,
    }),
  ]
}

/** The advice half of `permissionDeniedMessage`: the errno's answer first, then the operation's. */
function permissionSuggestionKey(refusal: PermissionRefusal, op: TransferOperationType, sourceSide: boolean): string {
  // A refusal from the far side has the same advice whichever side or operation
  // met it: an object store's key or paused account, Android's reserved folders,
  // or a server's account. None of it can mention this Mac.
  if (refusal === 'objectStoreAccount' || refusal === 'phone' || refusal === 'server') return refusal
  if (refusal === 'folderPermissions') return 'needsAdmin'
  if (refusal === 'systemProtected') return 'systemProtected'
  if (op === 'delete' || op === 'trash' || (sourceSide && op === 'move')) return 'delete'
  return sourceSide ? 'sourceRead' : 'default'
}

/**
 * The refusal for a destination folder that takes no writes, found out before
 * anything was created or its space measured. One sentence per reason the backend
 * could tell apart. ❗ Every sentence is about the FOLDER, never the device (a
 * phone's `/` refuses writes while its shared storage takes them), and
 * `unexplained` stays neutral rather than claiming read-only or a permission.
 */
function destinationNotWritableMessage(
  error: Extract<WriteOperationError, { type: 'destination_not_writable' }>,
): FriendlyErrorMessage {
  return {
    title: w(`destinationNotWritable.${error.reason}.title`),
    message: w(`destinationNotWritable.${error.reason}.message`),
    suggestion: w(`destinationNotWritable.${error.reason}.suggestion`),
  }
}

/**
 * Builds the message for a copy that stopped with one or more of the user's
 * originals off their names.
 *
 * Two facts, in that order: their file still exists and here is where, then why
 * the copy stopped. The second half comes from the cause's own message, so a
 * full disk still reads as a full disk instead of being flattened into "the copy
 * stopped". Split out to keep `getUserFriendlyMessage` under the complexity
 * ceiling.
 * The sentences about the originals come from `kept-aside-sentences.ts`.
 */
function originalsKeptAsideMessage(
  error: Extract<WriteOperationError, { type: 'originals_kept_aside' }>,
  operationType: TransferOperationType,
): FriendlyErrorMessage {
  const cause = getUserFriendlyMessage(error.cause, operationType)
  const rest = replacementSentences(error.recovered)
  const moved = offTheirNames(error.recovered)
  // The original has its name, or its full replacement does: why the run stopped is the news.
  if (moved.length === 0) {
    return { ...cause, message: [cause.message, ...rest].join(' ') }
  }
  const kept = keptAsideSentences(moved)
  return {
    title: w('originalsKeptAside.title'),
    message: [kept.moved, cause.message, ...rest].join(' '),
    suggestion: `${kept.next} ${cause.suggestion}`,
  }
}

/**
 * Builds the message for a move whose copy landed and whose original couldn't be
 * removed.
 *
 * The headline is the good news, because it's the part a reader would otherwise
 * get wrong: everything arrived, the original is still where it was, nothing is
 * lost. What refused the delete speaks through its own SUGGESTION (a locked file
 * still says "uncheck Locked"), and ❌ never its message: that one is worded for a
 * failed move ("you don't have permission to move files here"), which is exactly
 * the misreading this variant exists to prevent (cmdr-reports#17).
 */
function sourceNotRemovedMessage(
  error: Extract<WriteOperationError, { type: 'source_not_removed' }>,
  operationType: TransferOperationType,
): FriendlyErrorMessage {
  // ❗ Not the switch's own "start it again": that would only meet the files that arrived.
  const why =
    error.cause.type === 'direct_connection_off'
      ? w('sourceNotRemoved.directConnectionOff', { volumeName: escapeHtml(error.cause.volumeName) })
      : getUserFriendlyMessage(error.cause, operationType).suggestion
  return {
    title: w('sourceNotRemoved.title'),
    message: w('sourceNotRemoved.message', { landedAt: pathHtml(error.landedAt), path: pathHtml(error.path) }),
    suggestion: `${why} ${w('sourceNotRemoved.suggestion')}`,
  }
}

/**
 * Whether a missing Full Disk Access grant is a plausible explanation for a refusal,
 * and so whether a surface may offer that as the next step.
 *
 * Plausible, ❗ never proven: both codes also come back for an item that is genuinely
 * locked down, or on a volume that really has no Trash. So the offer is ADDITIVE, an
 * extra line under whatever the OS actually said, never a replacement for it.
 *
 * Lives here rather than beside the Rust enum because this is the only question anyone
 * asks of the value; splitting the vocabulary from the judgement keeps one rule in one
 * place. `trash-refused-messages.test.ts` walks every variant, so a new one can't
 * silently default into the offer.
 */
export function mayBeAPermissionGrantAway(reason: TrashRefusalKind): boolean {
  return reason === 'notPermitted' || reason === 'noTrashForVolume'
}

/** Each reason a trash was refused for, with its count, the strongest first. */
export function trashRefusedReasons(refused: {
  reason: TrashRefusalKind
  itemCount: number
  byReason?: TrashRefusedReason[]
}): TrashRefusedReason[] {
  const { reason, itemCount, byReason } = refused
  return byReason !== undefined && byReason.length > 0 ? byReason : [{ reason, itemCount }]
}

/**
 * The sentence naming how many items the OS turned down for one reason.
 *
 * Two surfaces share it: the error dialog for a batch where NOTHING went, and
 * the toast beside a batch that took some items and had to leave the rest
 * (`composeTrashRefusedToast`). One wording for one fact, so the partial ending
 * can't drift from the total one.
 */
export function trashRefusedCountSentence(reason: TrashRefusalKind, itemCount: number): string {
  return w(`trashRefused.message.${reason}`, { count: itemCount })
}

/**
 * The key that runs `commandId` right now, display-formatted, or `undefined` once no key
 * runs it, for a message that names it (its keyless sibling then names the command).
 * Snapshot semantics are right here: a transient error string isn't a live-updating
 * surface. ❌ Never a fall back to the default: a default the user removed runs nothing.
 */
function liveShortcut(commandId: 'file.deletePermanently' | 'file.rename'): string | undefined {
  return shortcutAsText(commandId, 'errorMessage')
}

/** A refused trash's advice; the five reasons that offer deleting permanently name its live key. */
function trashRefusedSuggestion(reason: TrashRefusalKind): string {
  if (
    reason !== 'trashNotWritable' &&
    reason !== 'noTrashForVolume' &&
    reason !== 'pastBinLimit' &&
    reason !== 'nameNotRecyclable' &&
    reason !== 'cloudDriveRefused'
  ) {
    return w(`trashRefused.suggestion.${reason}`)
  }
  const deletePermanentlyKey = liveShortcut('file.deletePermanently')
  return deletePermanentlyKey === undefined
    ? w(`trashRefused.suggestion.${reason}WithoutKey`)
    : w(`trashRefused.suggestion.${reason}WithKey`, { deletePermanentlyKey })
}

/**
 * A refused trash, worded from the reason the OS gave rather than from its sentence.
 *
 * ❗ It never says "try again" for a permission-shaped refusal. Retrying cannot change
 * one, and a real report came back describing exactly that advice, under a folded
 * "Technical details" that held the only useful part.
 */
function trashRefusedMessage(error: Extract<WriteOperationError, { type: 'trash_refused' }>): FriendlyErrorMessage {
  const reasons = trashRefusedReasons(error)
  const [strongest, ...others] = reasons.map(({ reason, itemCount }) => ({
    kept: trashRefusedCountSentence(reason, itemCount),
    advice: trashRefusedSuggestion(reason),
  }))
  // Several reasons in one batch: each keeps its own advice right behind it, since "close
  // them" and "raise the limit" are about different items. The strongest one's comes last, in
  // the dialog's own place for advice.
  const message = joinSentences([...others.flatMap(({ kept, advice }) => [kept, advice]), strongest.kept])
  const suggestion = strongest.advice
  // ❗ `onlineOnly` overrides the reason. An evicted cloud file refuses as 513
  // (`notPermitted`) as readily as 3328 (`noTrashForVolume`), so the reason can't
  // tell the two apart, and sending someone to System Settings to grant Full Disk
  // Access when their real problem is a file that lives on Dropbox's servers is a
  // wrong answer they'd act on. The backend reads the flag at the refusal
  // (`delete/cloud_trash.rs`).
  const offerGrant =
    hasCapability('fullDiskAccess') && fdaIsMissing() && !error.onlineOnly && mayBeAPermissionGrantAway(error.reason)
  return {
    title: w('trashRefused.title'),
    message,
    suggestion: offerGrant ? `${suggestion} ${w('trashRefused.suggestion.noFullDiskAccess')}` : suggestion,
  }
}

/**
 * The variants whose words come from the error's OWN fields and not from the operation,
 * so they need neither `operationType` nor `progressAtStop`.
 *
 * Split out of `getUserFriendlyMessage` to keep that switch inside the complexity limit,
 * and it reads better anyway: these answer a different question from the rest.
 * `null` means "not one of mine", never "no message".
 */
function fieldDrivenMessage(error: WriteOperationError): FriendlyErrorMessage | null {
  if (error.type === 'link_needs_consent') return linkNeedsConsentMessage(error)
  return namedItemMessage(error) ?? otherFieldDrivenMessage(error)
}

/**
 * The refusals whose words name one item and take nothing else from the error: that
 * item is the whole problem, so naming it is the message's job, and one sentence fits
 * every operation. Each family is `errors.write.<family>.{title,message,suggestion}`,
 * its message taking `{path}`.
 */
const NAMED_ITEM_FAMILY: Partial<Record<WriteOperationError['type'], string>> = {
  // A file sits where the destination folder, or one above it, has to be.
  // `error.path` is that FILE, which is often not the folder the user typed.
  // Refused before copy or move writes anything.
  destination_not_a_folder: 'destinationNotAFolder',
  // STATUS_DELETE_PENDING: the file is marked for deletion on the server but an
  // open handle is keeping it alive. Transient: retry-after-a-moment. Named,
  // because a move involves two files and "this file" didn't say which.
  delete_pending: 'deletePending',
  // An SMB sharing violation: another app, computer, or the server holds the
  // file open. Named for the same reason as `delete_pending` (cmdr-reports#110).
  file_in_use: 'fileInUse',
  // An S3 object in Glacier: one archived file deep in a selected folder is the
  // whole problem, and only a restore gets it back.
  source_in_cold_storage: 'sourceInColdStorage',
  // An S3 folder that lists empty but keeps keys no path can address (`p//x`):
  // named, so the dialog explains the empty pane instead of saying "not empty".
  folder_holds_unlisted_items: 'folderHoldsUnlistedItems',
  // A WebDAV server that can't be trusted to leave a taken name alone. It names the
  // file that was left out, since the ones before it may have landed.
  no_overwrite_guard: 'noOverwriteGuard',
  // A selection straddling a view (a backup's snapshots, an archive's inside, a
  // repository's history) and its drive. The item to leave out is the user's to find.
  sources_span_volumes: 'sourcesSpanVolumes',
  // Cmdr refused to clear the way because its note of the replace couldn't be
  // saved. It says the file stays, because that's what was at stake.
  landing_not_recorded: 'landingNotRecorded',
  // A drive that holds no links refused one the copy carries. It says the file
  // that was there stays, because an Overwrite put that at stake.
  links_not_supported: 'linksNotSupported',
  // Windows without Developer Mode refused a symlink the copy carries. It says the
  // drive is fine and what to turn on, since the refusal is Windows', not the drive's.
  links_need_developer_mode: 'linksNeedDeveloperMode',
  // An agent's move would carry private data along. It says nothing moved, and how a person
  // can move it.
  holds_protected: 'holdsProtected',
  // An agent's move would land something where programs start or private data sits.
  lands_protected: 'landsProtected',
  // An item picked for a copy, a move, or a compress that its folder lists and no lookup finds.
  // It says the item is there: "isn't there any more" sent people looking for a file they could see.
  item_out_of_reach: 'itemOutOfReach',
}

/** A `NAMED_ITEM_FAMILY` variant's message, or `null` for any other variant. */
function namedItemMessage(error: WriteOperationError): FriendlyErrorMessage | null {
  const family = NAMED_ITEM_FAMILY[error.type]
  return family === undefined || !('path' in error) ? null : namedItemSentences(family, error.path)
}

/** `errors.write.<family>.{title,message,suggestion}`, its message naming `path`. */
function namedItemSentences(family: string, path: string): FriendlyErrorMessage {
  return {
    title: w(`${family}.title`),
    message: w(`${family}.message`, { path: pathHtml(path) }),
    suggestion: w(`${family}.suggestion`),
  }
}

/**
 * A link to another server nobody allowed. Nothing went there, and only a person's
 * yes in a pane changes the answer, so the suggestion sends them there.
 */
function linkNeedsConsentMessage(
  error: Extract<WriteOperationError, { type: 'link_needs_consent' }>,
): FriendlyErrorMessage {
  return {
    title: w('linkNeedsConsent.title'),
    message: w('linkNeedsConsent.message', { server: error.server, target: error.target }),
    suggestion: w('linkNeedsConsent.suggestion'),
  }
}

function otherFieldDrivenMessage(error: WriteOperationError): FriendlyErrorMessage | null {
  const refusedArchiveEdit = archiveEditMessage(error)
  if (refusedArchiveEdit) return refusedArchiveEdit
  switch (error.type) {
    case 'trash_refused':
      return trashRefusedMessage(error)
    case 'read_only_device':
      return readOnlyMessage(error)
    case 'destination_not_writable':
      return destinationNotWritableMessage(error)
    case 'archive_missing_part':
      // The part's name, since bringing that one file back is the fix.
      return familyMessage('archiveMissingPart', { part: escapeHtml(error.part) })
    case 'direct_connection_off':
      return familyMessage('directConnectionOff', { volumeName: escapeHtml(error.volumeName) })
    case 'archive_entry_damaged':
      return {
        title: w('archiveEntryDamaged.title'),
        message: w('archiveEntryDamaged.message', { path: pathHtml(error.path) }),
        suggestion: w('archiveEntryDamaged.suggestion'),
      }
    // Worded like the listing's: the archive may be fine, and nobody should go
    // after a fresh copy of it.
    case 'archive_too_large':
      return {
        title: w('archiveTooLarge.title'),
        message: w('archiveTooLarge.message'),
        suggestion: w('archiveTooLarge.suggestion'),
      }
    case 'nested_archive_too_large':
      return {
        title: w('nestedArchiveTooLarge.title'),
        message: w('nestedArchiveTooLarge.message', { path: pathHtml(error.path) }),
        suggestion: w('nestedArchiveTooLarge.suggestion'),
      }
    default:
      return null
  }
}

/** A family whose message and suggestion fill in the same names. */
function familyMessage(family: string, params: Record<string, string>): FriendlyErrorMessage {
  return {
    title: w(`${family}.title`),
    message: w(`${family}.message`, params),
    suggestion: w(`${family}.suggestion`, params),
  }
}

/**
 * The mounted-drive refusal's wording, by what the operation would have done to
 * the drive (`action`, set by the refusing site): a delete walking into it, an
 * Overwrite replacing the folder holding it, or a move onto another drive
 * carrying its files off. A move can refuse either of the last two, so the
 * operation type can't pick.
 */
/** Each action reads differently: a delete loses the files, a move or a rename
 *  leaves macOS looking for the account in the wrong place. */
const HOME_FOLDER_FAMILY: Record<HomeFolderAction, string> = {
  delete: 'homeFolder',
  move: 'homeFolderMove',
  rename: 'homeFolderRename',
}

/** The home-folder refusal's copy, shared by the error dialog and the delete
 *  dialog's backstop refusal. `path` lands inside `<code>`, escaped. */
export function homeFolderMessage(
  path: string,
  relation: HomeFolderRelation,
  action: HomeFolderAction,
): FriendlyErrorMessage {
  const family = HOME_FOLDER_FAMILY[action]
  return {
    title: w(`${family}.title`),
    message: w(`${family}.message.${relation}`, { path: pathHtml(path) }),
    suggestion: homeFolderSuggestion(family, relation),
  }
}

/** Renaming the home folder itself jokes about the rename key, so it names the live one. */
function homeFolderSuggestion(family: string, relation: HomeFolderRelation): string {
  if (family !== 'homeFolderRename' || relation !== 'isHome') return w(`${family}.suggestion.${relation}`)
  const renameKey = liveShortcut('file.rename')
  return renameKey === undefined
    ? w('homeFolderRename.suggestion.isHomeWithoutKey')
    : w('homeFolderRename.suggestion.isHomeWithKey', { renameKey })
}

function mountedVolumeMessage(mountPoint: string, action: MountedVolumeAction): FriendlyErrorMessage {
  return {
    title: w('mountedVolumeInside.title'),
    message: w(`mountedVolumeInside.message.${action}`, { mountPoint: pathHtml(mountPoint) }),
    suggestion: w(`mountedVolumeInside.suggestion.${action}`),
  }
}

/**
 * Builds the message for a transfer that failed after keeping new files at the
 * destination.
 *
 * The cause speaks first and keeps its own title and advice, since it's why the
 * transfer stopped (a lost connection still says so, with its counts). One line
 * per group of kept files follows, saying where the new data is: without it,
 * someone finds their original gone and a scratch or ` (recovered)` file beside
 * it with no word about it.
 */
function newFilesKeptMessage(
  error: Extract<WriteOperationError, { type: 'new_files_kept' }>,
  operationType: TransferOperationType,
  progressAtStop: ProgressAtStop | null,
): FriendlyErrorMessage {
  const cause = getUserFriendlyMessage(error.cause, operationType, progressAtStop)
  const kept = error.kept.flatMap(keptFilesLine)
  return {
    title: cause.title,
    message: [cause.message, ...kept].join(' '),
    suggestion: cause.suggestion,
  }
}

/**
 * Builds the message for a permanent delete that ran to its end and left a folder standing.
 *
 * It says that the rest is gone, since a delete can't be undone and "Couldn’t delete" alone reads
 * as if nothing had happened. Why the folder stayed comes first: something is in it, or whatever
 * refused, whose title and advice then stand.
 */
function folderStayedMessage(
  error: Extract<WriteOperationError, { type: 'folder_stayed' }>,
  operationType: TransferOperationType,
  progressAtStop: ProgressAtStop | null,
): FriendlyErrorMessage {
  const path = pathHtml(error.path)
  const rest = w('folderStayed.rest')
  if (error.holdsItems) {
    return {
      title: w('folderStayed.title'),
      message: joinSentences([w('folderStayed.notEmpty', { path }), rest]),
      suggestion: w('folderStayed.suggestion'),
    }
  }
  const cause = getUserFriendlyMessage(error.cause, operationType, progressAtStop)
  // The catch-all's own sentence ("Couldn’t delete the file.") adds nothing to the folder's.
  const why = error.cause.type === 'io_error' ? [] : [cause.message]
  return {
    title: cause.title,
    message: joinSentences([w('folderStayed.stillThere', { path }), ...why, rest]),
    suggestion: cause.suggestion,
  }
}

/** The line for one group of kept files, or none for a fate that holds no new data. */
function keptFilesLine(group: StagedLeftovers): string[] {
  const fate = group.fate === 'landsWhenBack' ? 'landing' : group.fate === 'rescued' ? 'rescued' : null
  if (fate === null) return []
  const volumeName = escapeHtml(group.volumeName)
  return [
    group.count === 1
      ? w(`newFilesKept.${fate}.one`, { name: escapeHtml(group.exampleName), volumeName })
      : w(`newFilesKept.${fate}.many`, { count: group.count, volumeName }),
  ]
}

/**
 * The outcomes that WRAP another error as `cause` and word themselves around
 * that cause's own advice. Split out of `getUserFriendlyMessage` to keep its
 * switch inside the complexity limit. `null` means "not one of mine".
 */
function causeWrappingMessage(
  error: WriteOperationError,
  operationType: TransferOperationType,
  progressAtStop: ProgressAtStop | null,
): FriendlyErrorMessage | null {
  switch (error.type) {
    case 'originals_kept_aside':
      return originalsKeptAsideMessage(error, operationType)
    case 'source_not_removed':
      return sourceNotRemovedMessage(error, operationType)
    case 'new_files_kept':
      return newFilesKeptMessage(error, operationType, progressAtStop)
    case 'folder_stayed':
      return folderStayedMessage(error, operationType, progressAtStop)
    default:
      return null
  }
}

/**
 * The refusals whose sentence names what the OPERATION was doing, not only the
 * error's own fields. `null` means "not one of mine". Split out of
 * `getUserFriendlyMessage` to keep its switch inside the complexity limit.
 */
function operationWordedMessage(
  error: WriteOperationError,
  operationType: TransferOperationType,
): FriendlyErrorMessage | null {
  switch (error.type) {
    // A delete, an Overwrite, or a move that would have emptied a mounted drive:
    // named, because the mount can sit deep inside the folder, and it's what to
    // eject.
    case 'mounted_volume_inside':
      return mountedVolumeMessage(error.mountPoint, error.action)
    // The person's own home folder, or a folder holding it. The same words the
    // delete dialog shows when it refuses up front (`DeleteDialog.svelte`); this is
    // the path for a start that skipped the dialog (MCP, an AI suggestion).
    case 'home_folder':
      return homeFolderMessage(error.path, error.relation, error.action)
    // Names given per item (an approved suggestion) that can't all be used. One
    // sentence per rule, since each has its own way out, and none varies by
    // operation: nothing started.
    case 'named_leaves_refused':
      return {
        title: w('namedLeavesRefused.title'),
        message: w(`namedLeavesRefused.message.${error.reason}`, { path: pathHtml(error.path) }),
        suggestion: w(`namedLeavesRefused.suggestion.${error.reason}`),
      }
    // Two files on a server that macOS lists under one name: every path reaches the same one,
    // so Cmdr touched neither (#2229). One sentence for every operation, since nothing started.
    // Its mirror at the destination: the name is taken by a file no path reaches. ❌ Never
    // `destinationExists`, which says to delete a file that can't be deleted from here (#2318).
    case 'shares_its_name':
    case 'name_out_of_reach': {
      const family = error.type === 'shares_its_name' ? 'sharesItsName' : 'nameOutOfReach'
      return {
        title: w(`${family}.title`),
        message: w(`${family}.message`, { name: escapeHtml(lastName(error.path)) }),
        suggestion: w(`${family}.suggestion`),
      }
    }
    case 'duplicate_source_names':
      // Two selected items carry one name, so they'd both want
      // `<destination>/<name>`. Refused before anything is written, and the
      // message names the name plus one of the two folders it came from, since
      // "you picked two things called invoices" is only actionable once the user
      // can see which two.
      return {
        title: w('duplicateSourceNames.title'),
        message: w('duplicateSourceNames.message', {
          name: escapeHtml(error.name),
          first: pathHtml(error.first),
          second: pathHtml(error.second),
        }),
        suggestion: w(`duplicateSourceNames.suggestion.${operationType}`),
      }
    // An item out of an archive headed onto that archive itself: landing it
    // would replace the archive it's read from, with everything else in it.
    // Refused before anything was read or written, so it names both and says
    // nothing changed. Only copy and move reach it.
    case 'lands_on_its_own_archive':
      return {
        title: w(`landsOnItsOwnArchive.title.${operationType}`),
        message: w(`landsOnItsOwnArchive.message.${operationType}`, {
          source: pathHtml(error.source),
          archive: pathHtml(error.archive),
        }),
        suggestion: w('landsOnItsOwnArchive.suggestion'),
      }
    // A replace onto a file the OS can't tell from its source (no file id): it
    // might BE the source, so the operation stopped before replacing it (#1291).
    // Worded per operation, since what was at stake differs: a copy's original, a
    // move's item (or a folder it would merge into), a compress's source file.
    case 'cant_tell_if_same_file':
      return namedItemSentences(CANT_TELL_FAMILY[operationType] ?? 'cantTellIfSameFile', error.path)
    // The source was replaced, or grew or shrank, while Cmdr read it. A copy says the
    // source stays, because a move would otherwise look like it lost it. A compress says
    // which of the files it was, and that there's no archive.
    case 'source_changed':
      return namedItemSentences(operationType === 'compress' ? 'sourceChangedInCompress' : 'sourceChanged', error.path)
    default:
      return null
  }
}

/** The `cant_tell_if_same_file` family per operation; any other operation reads as a copy. */
const CANT_TELL_FAMILY: Partial<Record<TransferOperationType, string>> = {
  copy: 'cantTellIfSameFile',
  move: 'cantTellIfMovingOntoItself',
  compress: 'cantTellIfArchiveIsASource',
}

/**
 * Returns a user-friendly message for a transfer operation error.
 * Volume-agnostic: doesn't mention MTP, SMB, etc. directly.
 *
 * `progressAtStop` rides on the `write-error` event rather than on the error, so
 * a surface that only kept the error (a retained failure in the queue) passes
 * nothing and gets the sentence that needs no counts.
 *
 * The error's paths and names arrive in the app path's wire spelling, a name that isn't
 * UTF-8 as its escape, so every finished sentence reads through `withoutEscapes` (U+FFFD on
 * screen), as `t()` reads a `pathParam` through `displayPath`.
 */
export function getUserFriendlyMessage(
  error: WriteOperationError,
  operationType: TransferOperationType = 'copy',
  progressAtStop: ProgressAtStop | null = null,
): FriendlyErrorMessage {
  const friendly = friendlyMessageFor(error, operationType, progressAtStop)
  return {
    title: withoutEscapes(friendly.title),
    message: withoutEscapes(friendly.message),
    suggestion: withoutEscapes(friendly.suggestion),
  }
}

function friendlyMessageFor(
  error: WriteOperationError,
  operationType: TransferOperationType,
  progressAtStop: ProgressAtStop | null,
): FriendlyErrorMessage {
  const simpleFactory = simpleMessageFactories[error.type]
  if (simpleFactory) return simpleFactory(operationType)

  const fieldDriven = fieldDrivenMessage(error)
  if (fieldDriven) return fieldDriven

  const wrapping = causeWrappingMessage(error, operationType, progressAtStop)
  if (wrapping) return wrapping

  const perOperation = operationWordedMessage(error, operationType)
  if (perOperation) return perOperation

  const gone = volumeGoneMessage(error, operationType, progressAtStop)
  if (gone) return gone

  switch (error.type) {
    case 'permission_denied':
      return permissionDeniedMessage(error, operationType, progressAtStop)
    // The move kept every original, which is the whole message. Named when the
    // destination volume had a name to capture.
    case 'move_not_confirmed':
      return {
        title: w('moveNotConfirmed.title'),
        message: error.volumeName
          ? w('moveNotConfirmed.message.named', { volumeName: escapeHtml(error.volumeName) })
          : w('moveNotConfirmed.message.unnamed'),
        suggestion: w('moveNotConfirmed.suggestion'),
      }
    case 'insufficient_space':
      return {
        title: w('insufficientSpace.title'),
        message: w('insufficientSpace.message', {
          required: colorizeSize(formatByteSizeTiered(error.required)),
          available: colorizeSize(formatByteSizeTiered(error.available)),
        }),
        suggestion: w('insufficientSpace.suggestion'),
      }
    case 'invalid_name':
      // The destination refused the NAME, so it never looked the file up and a
      // retry re-sends the same impossible request. One transfer can descend a
      // whole subtree, so naming the offending file is the message's whole job:
      // `error.path` is the item the walker was on, not the top-level source.
      return {
        title: w('invalidName.title'),
        message: w('invalidName.message', { path: pathHtml(error.path) }),
        suggestion: w('invalidName.suggestion'),
      }
    case 'new_data_kept_at':
      // The new file landed complete and the one it was replacing is already
      // gone, so `keptAt` is the ONLY copy in existence. Naming it is the whole
      // job of this message: without it the user has an intact file they can't
      // find and an empty slot where their old one was.
      return {
        title: w('newDataKeptAt.title'),
        message: w('newDataKeptAt.message', {
          path: pathHtml(error.path),
          keptAt: pathHtml(error.keptAt),
        }),
        suggestion: w('newDataKeptAt.suggestion', { keptAt: pathHtml(error.keptAt) }),
      }
    case 'files_too_large_for_filesystem':
      return tooLargeForFilesystemMessage(error)
    default:
      return {
        title: titleForOperation('fallback.title', operationType),
        message: forOperation('fallback.message', operationType),
        suggestion: w('fallback.suggestion'),
      }
  }
}

export type { FriendlyErrorMessage } from './transfer-error-catalog'

// The dialog's other half, re-exported so callers keep one import for everything the dialog renders.
export { getTechnicalDetails } from './transfer-error-details'
