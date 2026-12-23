/**
 * One line per entry an operation left under another name, for the toasts: the summary after a
 * cancel, and a finished synchronize run's. The error dialog words the same entries in
 * `kept-aside-sentences.ts`.
 */

import { pathParam, tString } from '#lib/intl/messages.svelte.js'
import type { MessageKey } from '#lib/intl/keys.gen.js'
import type { KeptAsideReason, RecoveredOriginal } from '#lib/ipc/bindings.js'

/** The line for each reason. A `Record`, so a new reason is a compile error here. */
const LINE_KEYS: Record<KeptAsideReason, MessageKey> = {
  folderTookName: 'fileOperations.cancelRollback.recoveredOriginal',
  // It goes back by itself later, so its line says that too.
  inUse: 'fileOperations.cancelRollback.recoveredOriginalInUse',
  replaceInterrupted: 'fileOperations.cancelRollback.recoveredOriginal',
  replacementUnfinished: 'fileOperations.replacement.unfinished',
  nameTaken: 'fileOperations.cancelRollback.recoveredOriginal',
  leftOfReplaced: 'fileOperations.replacement.leftOver',
}

/** What happened to the entry and where it is now, by both full paths. */
export function keptAsideLine(entry: RecoveredOriginal): string {
  return tString(LINE_KEYS[entry.reason], { path: pathParam(entry.path), keptAt: pathParam(entry.keptAt) })
}
