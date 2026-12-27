/**
 * The `errors.write.*` catalog lookup the transfer error copy is built from, shared
 * by `transfer-error-messages.ts` and its split-out siblings. A RAW lookup through
 * `getMessage()`, never ICU `t()`: these values carry interpolated paths and HTML
 * escaping that collide with ICU's grammar (`#lib/error-messages/CLAUDE.md`).
 */
import { getMessage, tString } from '#lib/intl/messages.svelte.js'
import type { MessageKey } from '#lib/intl/keys.gen.js'
import type { TransferOperationType } from '../write-operation-types'
import { shortcutAsText } from '#lib/shortcuts/reactive-shortcuts.svelte.js'

/** Substitutes `{token}` placeholders in a catalog value with runtime strings. */
function interpolate(template: string, params: Record<string, string> = {}): string {
  let out = template
  for (const [name, value] of Object.entries(params)) {
    // A function, since `$$` and `$&` in a plain replacement string mean something, and a file name can hold them.
    out = out.replaceAll(`{${name}}`, () => value)
  }
  return out
}

/**
 * Raw catalog lookup for an `errors.write.*` key (no ICU). A string param replaces its `{token}`; a NUMBER param is the
 * raw count behind the value's `{name, plural, …}` block, which `getMessage()` resolves (`#lib/intl` § Raw plurals).
 */
export function w(key: string, params?: Record<string, string | number>): string {
  const strings: Record<string, string> = {}
  const counts: Record<string, number> = {}
  for (const [name, value] of Object.entries(params ?? {})) {
    if (typeof value === 'number') counts[name] = value
    else strings[name] = value
  }
  return interpolate(getMessage(`errors.write.${key}` as MessageKey, counts), strings)
}

/** The operations every per-operation `errors.write.*` sentence has words for. ❗ The rest (a synchronize run, a zip
 *  edit, a change of attributes or tags) read the field's `.other`: a key with no entry renders as itself. */
type WordedOperation = 'copy' | 'move' | 'delete' | 'trash' | 'compress'

export function isWorded(operationType: TransferOperationType): operationType is WordedOperation {
  return ['copy', 'move', 'delete', 'trash', 'compress'].includes(operationType)
}

/** `<field>.<operation>`, or `<field>.other` for an operation with no sentence of its own. */
export function forOperation(field: string, operationType: TransferOperationType): string {
  return w(`${field}.${isWorded(operationType) ? operationType : 'other'}`)
}

/** `<field>.<operation>` as a title. An operation without one is titled as the queue's toast is: "Couldn’t finish
 *  synchronizing". */
export function titleForOperation(field: string, operationType: TransferOperationType): string {
  return isWorded(operationType)
    ? w(`${field}.${operationType}`)
    : tString('queue.failureToast.title', { type: operationType })
}

export interface FriendlyErrorMessage {
  /** Short title for the error */
  title: string
  /** Main explanation of what happened */
  message: string
  /** Suggestion for what the user can do */
  suggestion: string
}

/**
 * The key that runs `commandId` right now, display-formatted, or `undefined` once no key
 * runs it, for a message that names it (its keyless sibling then names the command).
 * Snapshot semantics are right here: a transient error string isn't a live-updating
 * surface. ❌ Never a fall back to the default: a default the user removed runs nothing.
 */
export function liveShortcut(commandId: 'file.deletePermanently' | 'file.rename'): string | undefined {
  return shortcutAsText(commandId, 'errorMessage')
}
