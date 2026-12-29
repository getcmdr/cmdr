/**
 * "Run file operations in the background" (`fileOperations.runInBackground`, #1631): which of a
 * person's two starts shows no progress dialog. Off, Enter and the main button show it, and F2 is
 * the background start; on, the two trade places.
 *
 * The one reader of the setting, asked only where a PERSON starts something: the setup dialogs'
 * own presses, a skipped confirmation, paste, and Duplicate. ❌ Never in a dialog's `handleConfirm`
 * or in `startBirthOperation`: an MCP `dialog_confirm` says itself which one it wants, and a
 * permanent delete always shows its progress. `transfer/DETAILS.md` § "Background by default".
 */
import { getSetting } from '#lib/settings/index.js'
import type { QueuedConfirmKey } from './write-operation-types'

/** `main`: Enter, the main button, or a command with no dialog. `other`: F2 and the button that carries it. */
export type StartPress = 'main' | 'other'

/** Whether `press` starts with no progress dialog. */
export function startsInBackground(press: StartPress): boolean {
  const byDefault = getSetting('fileOperations.runInBackground')
  return press === 'main' ? byDefault : !byDefault
}

/** The press a key typed ahead of the dialog stands for. With none, the start is the plain one. */
export function pressOfQueuedKey(key: QueuedConfirmKey | undefined): StartPress {
  return key === 'F2' ? 'other' : 'main'
}
