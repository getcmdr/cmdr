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
import type { WriteOperationError, TransferOperationType, PermissionRefusal } from '#lib/file-explorer/types.js'
import type { StagedLeftovers } from '#lib/ipc/bindings.js'
import type { ProgressAtStop } from '#lib/tauri-commands/index.js'
import type { TransferTally } from '#lib/ipc/bindings.js'
import {
  forOperation,
  isWorded,
  liveShortcut,
  titleForOperation,
  w,
  type FriendlyErrorMessage,
} from './transfer-error-catalog'
import { getListingErrorMessage } from '#lib/error-messages/listing-error-messages.js'
import { tString } from '#lib/intl/messages.svelte.js'
import { volumeGoneMessage } from './transfer-error-volume-gone'
import { keptAsideSentences, offTheirNames, replacementSentences } from './kept-aside-sentences'
import { joinSentences } from '#lib/intl/sentence-join.js'
import { cantDeleteTitle, lockedItemMessage } from './folders-not-writable-message'
import { deletedSoFar, folderGoneMidway, movedSoFar, nothingMovedYet } from './transfer-error-so-far'
import { colorizeSize } from '#lib/file-explorer/selection/selection-info-utils.js'
import { escapeHtml } from '#lib/tooltip/tooltip.js'
import { pathHtml } from './path-html.js'
import { withoutEscapes } from '#lib/path/escape.js'
import { formatByteSizeTiered } from '#lib/units/index.js'
import { destinationExistsMessage } from './destination-exists-message'
import { archiveEditMessage } from './archive-edit-error-messages.js'
import { trashRefusedMessage } from './trash-refused-messages'
import { refusalMessage } from './refusal-error-messages'
import { shareLinkMessage } from './share-link-error-messages'

/** Simple error messages that only depend on the operation, not on error-specific fields. */
const simpleMessageFactories: Partial<
  Record<WriteOperationError['type'], (op: TransferOperationType) => FriendlyErrorMessage>
> = {
  source_not_found: (op) => ({
    title: w('sourceNotFound.title'),
    message: forOperation('sourceNotFound.message', op),
    suggestion: w('sourceNotFound.suggestion'),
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
  // Worded as the failure it is one kind of, until the summary dialog gives it words of its own (#261).
  source_damaged: (op) => ({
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
}

/**
 * A lock stopped it. A delete names the item and where it is, since it can sit deep inside the folder
 * picked. An Overwrite, a move, and a synchronize keep the general words.
 */
function fileLockedMessage(
  path: string,
  op: TransferOperationType,
  progress: ProgressAtStop | null,
): FriendlyErrorMessage {
  if (op !== 'delete') {
    return {
      title: w('fileLocked.title'),
      message: w('fileLocked.message'),
      suggestion: w('fileLocked.suggestion'),
    }
  }
  const { title, message, suggestion } = lockedItemMessage(path)
  return { title, message: joinSentences([message, ...deletedSoFar(op, progress)]), suggestion }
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
 * delete in all but name, so it takes the delete advice. A compress takes the neutral one.
 */
function permissionDeniedMessage(
  error: Extract<WriteOperationError, { type: 'permission_denied' }>,
  op: TransferOperationType,
  progress: ProgressAtStop | null,
): FriendlyErrorMessage {
  const sourceSide = error.side === 'source' && op !== 'delete' && op !== 'trash'
  const unnamed = sourceSide
    ? w(`permissionDenied.message.${sourceRefusedKey(op, error.path)}`, { path: pathHtml(error.path) })
    : forOperation('permissionDenied.message', op)
  const refused = error.refusedFolder
    ? w('permissionDenied.message.named', { folder: pathHtml(error.refusedFolder) })
    : unnamed
  return {
    title: op === 'delete' ? cantDeleteTitle(error.path) : w('permissionDenied.title'),
    message: joinSentences([refused, ...deletedSoFar(op, progress)]),
    suggestion: w(`permissionDenied.suggestion.${permissionSuggestionKey(error.refusal, op, sourceSide)}`),
  }
}

/** The source refused. A copy names the file it can't read, since the picked folder can hold thousands. */
function sourceRefusedKey(op: TransferOperationType, path: string): string {
  if (op === 'copy') return path === '' ? 'sourceCopy' : 'sourceCopyNamed'
  return op === 'move' ? 'sourceMove' : 'other'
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
  // ❗ Never "delete the original yourself" here: the newer zip may hold a newer one than the
  // copy that arrived, or none at all.
  if (error.cause.type === 'archive_changed_meanwhile') {
    return {
      title: w('archiveChangedMeanwhile.title'),
      message: w('sourceNotRemoved.zipChanged', {
        landedAt: pathHtml(error.landedAt),
        path: pathHtml(error.cause.path),
      }),
      suggestion: w('archiveChangedMeanwhile.suggestion'),
    }
  }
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
 * `message`, for a job a missing right stopped, beside the `button` that goes on from there. ❗ In place of "delete
 * the original yourself": the button does that, and looks at both files first.
 */
export function besideTheRest(
  message: FriendlyErrorMessage,
  error: WriteOperationError,
  operationType: TransferOperationType,
  button: string,
): FriendlyErrorMessage {
  const advice =
    error.type === 'source_not_removed'
      ? getUserFriendlyMessage(error.cause, operationType).suggestion
      : message.suggestion
  const goesOn = tString('fileOperations.partlyDone.restOnceAllowed', { button })
  return { ...message, suggestion: joinSentences([advice, goesOn]) }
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
  if (error.type === 'no_room_on_this_computer') {
    return {
      title: w('noRoomOnThisComputer.title'),
      message: w('noRoomOnThisComputer.message', {
        path: pathHtml(error.path),
        required: colorizeSize(formatByteSizeTiered(error.required)),
        available: colorizeSize(formatByteSizeTiered(error.available)),
      }),
      suggestion: w('noRoomOnThisComputer.suggestion'),
    }
  }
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
    // The listing's own words: the whole image is the trouble, whichever file was next.
    case 'disk_image':
      return getListingErrorMessage({ reason: 'diskImage', fault: error.fault })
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
      return archiveEditMessage(error)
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
      return refusalMessage(error, operationType) ?? shareLinkMessage(error)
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
 * nothing and gets the sentence that needs no counts. `tally` is for one that has the numbers from
 * elsewhere: a move to a server reports them on its kept row alone.
 *
 * The error's paths and names arrive in the app path's wire spelling, a name that isn't
 * UTF-8 as its escape, so every finished sentence reads through `withoutEscapes` (U+FFFD on
 * screen), as `t()` reads a `pathParam` through `displayPath`.
 */
export function getUserFriendlyMessage(
  error: WriteOperationError,
  operationType: TransferOperationType = 'copy',
  progressAtStop: ProgressAtStop | null = null,
  tally: TransferTally | null = progressAtStop?.tally ?? null,
): FriendlyErrorMessage {
  const midway = folderGoneMidway(error, progressAtStop?.tally)
  const friendly = midway ?? friendlyMessageFor(error, operationType, progressAtStop)
  return {
    title: withoutEscapes(friendly.title),
    message: withoutEscapes(
      joinSentences([
        friendly.message,
        ...movedSoFar(operationType, progressAtStop),
        ...nothingMovedYet(operationType, error, tally),
      ]),
    ),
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
    case 'destination_exists':
      return destinationExistsMessage(error.path, operationType)
    case 'file_locked':
      return fileLockedMessage(error.path, operationType, progressAtStop)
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
