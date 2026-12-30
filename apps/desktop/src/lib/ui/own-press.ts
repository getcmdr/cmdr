/**
 * Whether what comes up now still answers the person's own press. A background job that stops at
 * once to ask for a password was started a moment ago by their Enter or click, and they're waiting
 * for it; one that asks later may land under someone typing elsewhere (`UnlockDialog`'s `arrival`).
 *
 * A start takes `lastOwnPress()` as it begins, and whoever asks later hands it to `isStillOwnPress`:
 * true for a moment, and only while the person has pressed nothing since.
 */

/** How long after the press a question still counts as its answer. */
export const OWN_PRESS_MS = 2000

/** One key press or click, compared by identity. */
export interface OwnPress {
  readonly at: number
  /** A letter typed into something starts nothing, so whatever begins after one wasn't started by it. */
  readonly typed: boolean
}

let last: OwnPress | null = null

function isTyped(event: KeyboardEvent): boolean {
  if (event.key.length !== 1 || event.metaKey || event.ctrlKey) return false
  // Space on a button presses it.
  return !(event.key === ' ' && event.target instanceof HTMLButtonElement)
}

function noteKey(event: KeyboardEvent): void {
  // A held key is still the same press.
  if (event.repeat) return
  last = { at: Date.now(), typed: isTyped(event) }
}

function noteClick(): void {
  last = { at: Date.now(), typed: false }
}

/**
 * Starts listening, and returns the stop. In the capture phase on `window`, since dialogs stop their
 * keys from going further.
 */
export function startOwnPressWatch(): () => void {
  window.addEventListener('keydown', noteKey, true)
  window.addEventListener('pointerdown', noteClick, true)
  return () => {
    window.removeEventListener('keydown', noteKey, true)
    window.removeEventListener('pointerdown', noteClick, true)
    last = null
  }
}

/** The press that starts what begins now, or `null` when the last thing pressed was typing. */
export function lastOwnPress(): OwnPress | null {
  return last?.typed === false ? last : null
}

/** Whether `press` was a moment ago, with nothing pressed since. */
export function isStillOwnPress(press: OwnPress | null): boolean {
  return press !== null && press === last && Date.now() - press.at <= OWN_PRESS_MS
}
