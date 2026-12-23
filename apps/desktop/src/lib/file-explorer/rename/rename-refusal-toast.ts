import { addToastForPane, type ToastOriginPane } from '#lib/ui/toast/index.js'

/** The least time a refusal stays up: the toast's own default. */
const SHORTEST_MS = 4000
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
 * sentences and a way on (#2318), which a toast's default four seconds would take away mid-sentence.
 */
export function showRenameRefusal(pane: ToastOriginPane, message: string): void {
  addToastForPane(pane, message, {
    level: 'error',
    timeoutMs: Math.max(SHORTEST_MS, readingMs(message)),
  })
}
