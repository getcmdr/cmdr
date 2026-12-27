/** Who speaks for a move's undated originals: its completion message, or the question about them. */

import { getSetting } from '#lib/settings/index.js'
import type { AppearedDuringMove } from '#lib/ipc/bindings.js'

/**
 * What a move's completion message says stayed, without the originals `undated-originals.svelte.ts` speaks for: they're
 * asked about, or deleted by the setting, a moment later. With the setting on Keep nobody else says
 * so, and the message does.
 */
export function leftBesidesUndated(left: AppearedDuringMove | null): AppearedDuringMove | null {
  if (!left || left.undatedCount === 0 || getSetting('fileOperations.undatedOriginals') === 'keep') return left
  const unprovenCount = Math.max(0, left.unprovenCount - left.undatedCount)
  const rest = left.itemCount + left.changedCount + unprovenCount + left.notHeldCount + left.streamsKeptCount
  return rest > 0 ? { ...left, unprovenCount } : null
}
