/**
 * The transfer dialog's destination box: SHOWN text over an address.
 *
 * The `<input>` binds `text`, the address it was last set from with every escape as U+FFFD
 * (`#lib/path/escape`): an input would draw an escape's raw glyph. `path`, which every logic
 * read takes, is the BACKEND's reading of that text (`editedDestination`, over
 * `AppNameBuf::from_edit`): what the person left untouched keeps the prefill's or a source's
 * own spelling. The frontend only shows text. ❌ Set the box only through `set`, ❌ never with
 * `displayPath` (its pick and S3-account removal would change the path). `DETAILS.md` § "The
 * box shows text, `editedPath` is the address".
 *
 * Construct it during a component's init: it asks the backend from an `$effect`.
 */

import { editedDestination } from '#lib/tauri-commands/index.js'
import { withoutEscapes } from '#lib/path/escape.js'
import { getAppLogger } from '#lib/logging/logger.js'

const log = getAppLogger('transferDialog')

/** One backend answer: the address `text` means against the prefill `address`. */
interface Reading {
  text: string
  address: string
  path: string
}

export class DestinationBox {
  /** What the person sees and edits. */
  text = $state('')
  /** The address the box was last set from. */
  #address = $state('')
  /** The latest answer the backend gave, for the text and prefill it was asked about. */
  #reading = $state<Reading | null>(null)
  readonly #sourcePaths: readonly string[]
  /** The latest ask in flight (or answered): `true` once the backend answered it. */
  #asking: Promise<boolean> = Promise.resolve(true)

  constructor(address: string, sourcePaths: readonly string[]) {
    this.#sourcePaths = sourcePaths
    this.set(address)
    $effect(() => {
      const asked = { text: this.text, address: this.#address }
      const reading = this.#reading
      if (reading !== null && this.#isNow(reading)) return
      this.#asking = editedDestination(asked.address, asked.text, [...this.#sourcePaths]).then(
        (path) => {
          // A later keystroke asked again; only the answer for what's in the box now counts.
          if (this.#isNow(asked)) this.#reading = { ...asked, path }
          return true
        },
        (e: unknown) => {
          log.warn('The destination box could not be read back to its address: {error}', { error: e })
          return false
        },
      )
    })
  }

  /**
   * Resolves once `path` is the backend's reading of what's in the box now, so a confirm sends
   * the address the person meant: `true`, or `false` when the backend couldn't answer (the
   * confirm then doesn't go).
   */
  async whenSettled(): Promise<boolean> {
    // Each turn waits for the latest ask; the effect makes a new one a microtask after an edit.
    for (let turn = 0; turn < 50 && !this.settled; turn++) {
      if (!(await this.#asking)) return false
    }
    return this.settled
  }

  /**
   * The address the box means. Reactive. While the backend's reading of a new edit is on its
   * way this is the text itself (what it is whenever no escape is involved); `settled` says
   * when it's the backend's answer, which a confirm waits for.
   */
  get path(): string {
    const reading = this.#reading
    return reading !== null && this.#isNow(reading) ? reading.path : this.text
  }

  /** Whether `path` is the backend's reading of what's in the box now. */
  get settled(): boolean {
    const reading = this.#reading
    return reading !== null && this.#isNow(reading)
  }

  /** Fills the box from `address`, showing it as a person reads it: its own address, as is. */
  set(address: string) {
    this.#address = address
    this.text = withoutEscapes(address)
    this.#reading = { text: this.text, address, path: address }
  }

  /** Whether `asked` is about what's in the box now. */
  #isNow(asked: { text: string; address: string }): boolean {
    return asked.text === this.text && asked.address === this.#address
  }
}
