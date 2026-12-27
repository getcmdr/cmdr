/**
 * The title an error report's note opens with: the one on screen, ❌ never with an item's name. A delete's title names
 * what's in the way (`cantDeleteTitle`), and the note ships as text, where nothing marks a name for hashing.
 */
import type { TransferOperationType } from '#lib/file-explorer/types.js'
import type { WriteOperationError } from '../write-operation-types'
import { formatInteger } from '#lib/intl/number-format.js'
import { blockedCount } from './folders-not-writable-message'
import { w } from './transfer-error-catalog'
import { getUserFriendlyMessage } from './transfer-error-messages'

export function titleForReport(error: WriteOperationError, operationType: TransferOperationType): string {
  if (error.type === 'folders_not_writable') {
    return w('foldersNotWritable.title.some', {
      blockedText: formatInteger(blockedCount(error)),
      totalText: formatInteger(error.itemCount),
    })
  }
  if (operationType === 'delete' && error.type === 'file_locked') return w('fileLocked.title')
  if (operationType === 'delete' && error.type === 'permission_denied') return w('permissionDenied.title')
  return getUserFriendlyMessage(error, operationType).title
}
