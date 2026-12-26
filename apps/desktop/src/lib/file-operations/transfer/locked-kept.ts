/**
 * What a move left where it was because it was Locked, a sentence per kind: what the person chose to
 * skip, then what macOS keeps locked (`crates/cmdr-operations/DETAILS.md` § "Moving Locked items").
 * Shared by the completion toast and the progress dialog's done state, so both say the same.
 */

import { tString } from '#lib/intl/messages.svelte.js'
import { formatInteger } from '#lib/intl/number-format.js'
import type { LockedKept } from '#lib/ipc/bindings.js'

export function lockedKeptSentences(kept: LockedKept | null | undefined): string[] {
  if (!kept) return []
  const { skipped, systemLocked } = kept
  const sentences: string[] = []
  if (skipped > 0) {
    sentences.push(tString('transfer.lockedSkipped', { count: skipped, countText: formatInteger(skipped) }))
  }
  if (systemLocked > 0) {
    sentences.push(
      tString('transfer.systemLockedKept', { count: systemLocked, countText: formatInteger(systemLocked) }),
    )
  }
  return sentences
}
