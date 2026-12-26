/**
 * What the Extract mode (⌥F9) adds to a transfer, in the three shapes it takes on its way: the
 * picked archives the dialog offers, what a confirm decided, and the one archive an operation
 * extracts. `DETAILS.md` § "Extract mode".
 */

import type { ExtractLanding } from '#lib/ipc/bindings.js'
import type { DialogOperation, TransferOperationType } from '../write-operation-types'

export type { ExtractLanding } from '#lib/ipc/bindings.js'

/** An archive among the picked rows. */
export interface PickedArchive {
  path: string
  name: string
}

/** The archives among the picked rows, which is what makes the dialog offer Extract. Never empty of `archives`. */
export interface ExtractableRows {
  archives: readonly PickedArchive[]
  /** Picked rows Extract leaves alone (`extractSelection`), which the dialog says. */
  skipped: number
}

/** What a confirm in Extract mode decided: which archives start, and where each one lands. */
export interface ExtractChoice {
  archivePaths: string[]
  landing: ExtractLanding
}

/**
 * The one archive an operation extracts. ❗ An operation carrying this is a `copy` everywhere
 * downstream (progress, events, history), but its start, and every RE-start (a retry, the password
 * prompt), goes to `extractArchive`: `copyBetweenVolumes` would copy the archive FILE instead.
 */
export interface ExtractStart {
  archivePath: string
  landing: ExtractLanding
}

/** What the backend runs for a mode of the dialog: an extract is a copy out of the archive. */
export function operationTypeFor(mode: DialogOperation): TransferOperationType {
  return mode === 'extract' ? 'copy' : mode
}
