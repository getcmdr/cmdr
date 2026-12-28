/**
 * Keeps the drive status button from blinking: a state gets its words only once it has lasted
 * {@link WORDS_AFTER_MS}, and words that are up stay at least {@link WORDS_STAY_MS}.
 *
 * What shows at once: a drive's first state (a pane that just opened it, wordless for the first
 * second), a state that has no words, and an outdated index's clock. What waits: any other change to a state with words, which
 * leaves the button as it was until the second is over, so a session that drops and comes back within
 * it changes nothing. ❗ Only the BUTTON waits; the menu and the switcher read the live status.
 *
 * Call it during component init: it owns an `$effect`.
 */

import { untrack } from 'svelte'
import type { DriveStatus } from './drive-status'

/** How long a state has to last before the button says it. */
export const WORDS_AFTER_MS = 1000
/** How long the button keeps saying it, even when the state is over. */
export const WORDS_STAY_MS = 3000

/** What the button shows: a status, and whether its words are up. */
export interface ShownStatus {
  status: DriveStatus
  words: string | null
}

/** The drive the button stands for right now, and its live status. */
interface LiveStatus {
  volumeId: string
  status: DriveStatus
}

interface Held extends ShownStatus {
  volumeId: string
  /** When the words went up, or `null` while there are none. */
  wordsSince: number | null
}

export function createStatusDwell(read: () => LiveStatus | null): { readonly shown: ShownStatus | null } {
  let held = $state.raw<Held | null>(untrack(() => wordless(read())))
  let timer: ReturnType<typeof setTimeout> | null = null
  /** The change the timer is for, so a state that ticks (a scan's count) doesn't start it over. */
  let waitingFor: string | null = null

  function stopWaiting(): void {
    if (timer !== null) clearTimeout(timer)
    timer = null
    waitingFor = null
  }

  /** Puts the live status up, with its words if it has any. */
  function show({ volumeId, status }: LiveStatus): void {
    stopWaiting()
    held = { volumeId, status, words: status.words, wordsSince: status.words === null ? null : Date.now() }
  }

  /** Shows whatever is live in `ms`, unless this very change is on its way already. */
  function showIn(ms: number, change: string): void {
    if (waitingFor === change) return
    stopWaiting()
    waitingFor = change
    timer = setTimeout(() => {
      const live = untrack(read)
      if (live) show(live)
    }, ms)
  }

  function follow(live: LiveStatus | null): void {
    // Another drive, or none: nothing of the last one's stays, its words least of all.
    if (live === null || held?.volumeId !== live.volumeId) {
      stopWaiting()
      held = wordless(live)
    }
    if (live === null || held === null) return

    const { status } = live
    const sameState = status.state === held.status.state
    if (sameState && (status.words === null) === (held.words === null)) {
      stopWaiting()
      held = { ...held, status, words: status.words }
      return
    }
    // An outdated index is a clock from the first moment; only its words have to wait.
    if (!sameState && held.words === null && status.tone === 'outdated') held = wordless(live)
    const leftToStay = held?.wordsSince == null ? 0 : held.wordsSince + WORDS_STAY_MS - Date.now()
    const wait = Math.max(leftToStay, status.words === null ? 0 : WORDS_AFTER_MS)
    if (wait <= 0) show(live)
    else showIn(wait, `${status.state}:${String(status.words !== null)}`)
  }

  $effect(() => {
    const live = read()
    untrack(() => {
      follow(live)
    })
  })
  $effect(() => stopWaiting)

  return {
    get shown() {
      return held
    },
  }
}

/** A drive the button just met: its glyph at once, its words once they've earned their place. */
function wordless(live: LiveStatus | null): Held | null {
  return live && { ...live, words: null, wordsSince: null }
}
