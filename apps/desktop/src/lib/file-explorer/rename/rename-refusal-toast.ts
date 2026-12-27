import { addToastForPane, type ToastOriginPane } from '#lib/ui/toast/index.js'
import { DEFAULT_TOAST_MS, NEXT_STEP_TOAST_MS } from '#lib/ui/toast/toast-store.svelte.js'
import type { RenameRefusal } from './rename-operations'

/** About 17 characters a second, a calm reading pace. */
const MS_PER_CHARACTER = 60
/** A Chinese character carries about as much as three letters. */
const MS_PER_HAN_CHARACTER = 180

function readingMs(message: string): number {
  const han = message.match(/\p{Script=Han}/gu)?.length ?? 0
  return (message.length - han) * MS_PER_CHARACTER + han * MS_PER_HAN_CHARACTER
}

/**
 * Says why a rename didn't happen, for as long as the words take to read. Two look-alike names need a few
 * sentences and a way on (#2318), which a toast's default four seconds would take away mid-sentence. One that
 * names a next step ("Unlock it, then try again") stays at least as long as any toast that does.
 */
export function showRenameRefusal(pane: ToastOriginPane, { message, namesNextStep = false }: RenameRefusal): void {
  addToastForPane(pane, message, {
    level: 'error',
    timeoutMs: Math.max(namesNextStep ? NEXT_STEP_TOAST_MS : DEFAULT_TOAST_MS, readingMs(message)),
  })
}
