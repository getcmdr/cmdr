/**
 * Where a once-ever toast's "You'll only see this once." goes (`ToastOptions.once`).
 *
 * The frame provides a slot; every `ToastActions` row inside the toast registers with it and
 * draws the note above its buttons, so the user reads it before choosing. A body with no action
 * row leaves the slot unclaimed, and the frame draws the note under the body instead. Bodies
 * never place the note themselves, so a new once-ever toast can't forget it.
 */

import { getContext, setContext, untrack } from 'svelte'

const ONCE_NOTE_KEY = Symbol('toast-once-note')

export class OnceNoteSlot {
  /** How many action rows are mounted in this toast. Zero: the frame draws the note itself. */
  actionRows = $state(0)
  readonly #isOnce: () => boolean

  constructor(isOnce: () => boolean) {
    this.#isOnce = isOnce
  }

  get once(): boolean {
    return this.#isOnce()
  }
}

/** The toast frame's side. `isOnce` is a getter so a same-id re-raise can flip it. */
export function provideOnceNoteSlot(isOnce: () => boolean): OnceNoteSlot {
  const slot = new OnceNoteSlot(isOnce)
  setContext(ONCE_NOTE_KEY, slot)
  return slot
}

/**
 * An action row's side: registers the row for as long as it's mounted. Returns the slot, or
 * `undefined` outside a toast (a row rendered in a test or the Debug gallery on its own).
 */
export function registerActionRow(): OnceNoteSlot | undefined {
  const slot = getContext<OnceNoteSlot | undefined>(ONCE_NOTE_KEY)
  if (!slot) return undefined
  // In an effect, ❌ not at init: a row mounts while the frame renders, and writing state the
  // frame's template reads from inside that render throws `state_unsafe_mutation`. `untrack`
  // keeps the `++` (a read too) from making the effect rerun on its own write.
  $effect.pre(() => {
    untrack(() => {
      slot.actionRows++
    })
    return () => {
      untrack(() => {
        slot.actionRows--
      })
    }
  })
  return slot
}
