/**
 * The systems the translator capture photographs, one row each: the one place that says where a
 * system's artifacts live, which twin field couples its pictures, and whose words they show.
 *
 * macOS photographs the whole app and couples `@key.screenshot`, into `screenshots/` itself. Every
 * other system is a SUPPLEMENT: it exists for the texts that read differently there, so it couples
 * only those (`hasOwnText`), through a twin field of its own, from a folder of its own. That's what
 * keeps a Linux run from ever moving a macOS coupling, and the other way round.
 *
 * Adding a system (Windows) is a row in `SUPPLEMENT_PLATFORMS` plus its launch in
 * `i18n-capture.ts`'s `captureHost`; the report, the OCR text, the coupler, the coverage report,
 * and the store read the row. `src/lib/intl/messages/DETAILS.md` § Another system's pictures.
 *
 * Pure: no filesystem.
 */

import type { PlatformSelectReader } from '../src/lib/intl/platform-select.ts'
import { pickPlatformBranch } from '../src/lib/intl/platform-select.ts'

/** A system beside macOS that has pictures of its own. */
export interface SupplementPlatform {
  /** Its folder under `messages/screenshots/`, and the value of `CMDR_I18N_CAPTURE_PLATFORM`. */
  id: 'linux'
  /** The system's name in reports. */
  name: string
  /** The twin field naming a key's picture on this system: `linux/<image>.png`. */
  twinField: 'screenshotLinux'
  /**
   * Whose words the pictures show. Linux splits by desktop, and one run photographs one desktop:
   * GNOME, the default of the largest distributions.
   */
  reader: PlatformSelectReader
  /** The command that retakes this system's pictures. */
  command: string
}

export const SUPPLEMENT_PLATFORMS: readonly SupplementPlatform[] = [
  {
    id: 'linux',
    name: 'Linux',
    twinField: 'screenshotLinux',
    reader: 'linuxGnome',
    command: 'pnpm i18n:shots:linux',
  },
]

/** The supplement a Node `process.platform` captures, or null where it captures the macOS set (or nothing). */
export function supplementFor(nodePlatform: NodeJS.Platform): SupplementPlatform | null {
  return SUPPLEMENT_PLATFORMS.find(({ id }) => id === nodePlatform) ?? null
}

/** Whether this system reads other English than macOS does, which is what earns a key a picture of its own there. */
export function hasOwnText(english: string, { reader }: Pick<SupplementPlatform, 'reader'>): boolean {
  return pickPlatformBranch(english, reader) !== pickPlatformBranch(english, 'macos')
}
