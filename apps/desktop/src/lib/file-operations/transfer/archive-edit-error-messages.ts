/**
 * The friendly messages for a compress Cmdr refuses from its plan (a zip or a
 * 7z, so they say "archive"), and for an edit INSIDE a zip: each names the entry
 * at fault, since it's rarely the one the user touched. Composed like the rest of `transfer-error-messages.ts`, which calls in here.
 */
import type { WriteOperationError } from '#lib/file-explorer/types.js'
import { colorizeSize } from '#lib/file-explorer/selection/selection-info-utils.js'
import { formatInteger } from '#lib/intl/number-format.js'
import { escapeHtml } from '#lib/tooltip/tooltip.js'
import { formatWholeByteSizeTiered } from '#lib/units/index.js'
import { pathHtml } from './path-html.js'
import { w, type FriendlyErrorMessage } from './transfer-error-catalog.js'

/** The message for a refused compress or zip edit, or `null` for any other error. */
export function archiveEditMessage(error: WriteOperationError): FriendlyErrorMessage | null {
  switch (error.type) {
    // An entry the archive reader would hide. Named, because one entry deep
    // in a selected folder is the whole problem, and the reason picks the
    // sentence since each one needs a different picture of what's wrong.
    case 'archive_entry_name_refused':
      return {
        title: w('archiveEntryNameRefused.title'),
        message: w(`archiveEntryNameRefused.message.${error.reason}`, { entry: escapeHtml(error.entry) }),
        suggestion: w('archiveEntryNameRefused.suggestion'),
      }
    // Both names, plus where they'd meet: the backslash look-alike is the usual
    // cause, and neither name alone shows the clash.
    case 'archive_entry_names_collide':
      return {
        title: w('archiveEntryNamesCollide.title'),
        message: w('archiveEntryNamesCollide.message', {
          entry: escapeHtml(error.entry),
          other: escapeHtml(error.other),
          archivePath: pathHtml(error.archivePath),
        }),
        suggestion: w('archiveEntryNamesCollide.suggestion'),
      }
    // The limit itself, so the person can tell how far over they are and split
    // the selection to fit. Only the item count isn't a size, and the sizes are
    // round ones, which round down in either kind of unit, so "more than" stays true.
    case 'archive_too_big_to_open':
      return {
        title: w('archiveTooBigToOpen.title'),
        message: w(`archiveTooBigToOpen.message.${error.limit}`, {
          max: error.limit === 'items' ? formatInteger(error.max) : colorizeSize(formatWholeByteSizeTiered(error.max)),
        }),
        // Only a 7z's list has a memory limit, so the same items make a zip.
        suggestion: w(
          error.limit === 'listMemory' ? 'archiveTooBigToOpen.suggestionZip' : 'archiveTooBigToOpen.suggestion',
        ),
      }
    // Both the zip and the shared name: the name alone doesn't say which zip,
    // and Cmdr's own listing shows only one of the two. The name is null when
    // Cmdr's reader couldn't parse the zip, so a sentence without it stands in.
    case 'archive_duplicate_entry_name':
      return {
        title: w('archiveDuplicateEntryName.title'),
        message:
          error.name === null
            ? w('archiveDuplicateEntryName.messageUnnamed', { path: pathHtml(error.path) })
            : w('archiveDuplicateEntryName.message', { name: escapeHtml(error.name), path: pathHtml(error.path) }),
        suggestion: w('archiveDuplicateEntryName.suggestion'),
      }
    // Named, because the protected entry is rarely the one the user touched.
    case 'archive_encrypted_entry':
      return {
        title: w('archiveEncryptedEntry.title'),
        message: w('archiveEncryptedEntry.message', {
          name: escapeHtml(error.name),
          path: pathHtml(error.path),
        }),
        suggestion: w('archiveEncryptedEntry.suggestion'),
      }
    // Both names, since the clash is between two entries of one zip.
    case 'archive_entry_under_file':
      return {
        title: w('archiveEntryUnderFile.title'),
        message: w('archiveEntryUnderFile.message', {
          entry: escapeHtml(error.entry),
          file: escapeHtml(error.file),
          path: pathHtml(error.path),
        }),
        suggestion: w('archiveEntryUnderFile.suggestion'),
      }
    // Named, since one missing item of many stops the whole edit.
    case 'archive_entry_not_found':
      return {
        title: w('archiveEntryNotFound.title'),
        message: w('archiveEntryNotFound.message', { name: escapeHtml(error.name), path: pathHtml(error.path) }),
        suggestion: w('archiveEntryNotFound.suggestion'),
      }
    case 'archive_changed_meanwhile':
      return {
        title: w('archiveChangedMeanwhile.title'),
        message: w('archiveChangedMeanwhile.message', { path: pathHtml(error.path) }),
        suggestion: w('archiveChangedMeanwhile.suggestion'),
      }
    default:
      return null
  }
}
