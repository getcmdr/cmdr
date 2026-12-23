/**
 * What a compress says at its end when it asked about an archive Cmdr couldn't open
 * (`../unopenable-archive.svelte.ts`): which archive it is now, so nobody wonders later why Cmdr
 * can't open it, or where the zip came from. In the completion toast and on the progress dialog's
 * done state alike.
 */

import { tString } from '#lib/intl/messages.svelte.js'
import type { AskedAboutArchive } from '#lib/ipc/bindings.js'
import { shownName } from '#lib/path/escape.js'
import { lastName } from '#lib/path/grammar.js'

export function askedAboutArchiveSentences(asked: AskedAboutArchive | null | undefined): string[] {
  if (!asked) return []
  return [
    asked.kind === 'madeAnyway'
      ? tString('transfer.compress.madeAnyway')
      : tString('transfer.compress.madeZip', { name: shownName(lastName(asked.path)) }),
  ]
}
