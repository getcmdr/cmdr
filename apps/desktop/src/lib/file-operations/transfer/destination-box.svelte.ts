/**
 * The transfer dialog's destination box: SHOWN text over an address.
 *
 * The `<input>` binds `text`, the address it was last set from with every escape as U+FFFD
 * (`#lib/path/escape`): an input would draw an escape's raw glyph. `path`, which every logic
 * read takes, maps the typed text back against that address and the sources
 * (`addressOfShownPath`). ❌ Set the box only through `set`, ❌ never with `displayPath` (its
 * pick and S3-account removal would change the path). `DETAILS.md` § "The box shows text,
 * `editedPath` is the address".
 */

import { withoutEscapes } from '#lib/path/escape.js'
import { addressOfShownPath } from './transfer-dialog-utils'

export class DestinationBox {
  /** What the person sees and edits. */
  text = $state('')
  /** The address the box was last set from. */
  #address = $state('')
  readonly #sourcePaths: readonly string[]

  constructor(address: string, sourcePaths: readonly string[]) {
    this.#sourcePaths = sourcePaths
    this.set(address)
  }

  /** The address the box means. Reactive: it reads the two runes above. */
  get path(): string {
    return addressOfShownPath(this.text, [this.#address, ...this.#sourcePaths])
  }

  /** Fills the box from `address`, showing it as a person reads it. */
  set(address: string) {
    this.#address = address
    this.text = withoutEscapes(address)
  }
}
