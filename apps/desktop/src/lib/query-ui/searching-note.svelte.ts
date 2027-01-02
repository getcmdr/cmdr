/**
 * When a search has gone on long enough to say "Searching…": a quicker answer replaces the rows
 * with nothing said, which is what keeps typing calm.
 */

export const SEARCHING_NOTE_MS = 300

/** Call while a component initializes: the clock is an effect of it. */
export function createSearchingNote(isSearching: () => boolean): { readonly isDue: boolean } {
  let isDue = $state(false)
  $effect(() => {
    if (!isSearching()) return
    const timer = setTimeout(() => {
      isDue = true
    }, SEARCHING_NOTE_MS)
    return () => {
      clearTimeout(timer)
      isDue = false
    }
  })
  return {
    get isDue() {
      return isDue
    },
  }
}
