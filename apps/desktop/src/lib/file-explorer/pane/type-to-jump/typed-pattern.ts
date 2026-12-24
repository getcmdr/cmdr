/**
 * What the person typed in a pane, for quick find (⌘⇧F) to carry into a search of the
 * folder and everything under it. Either typing mode counts: Filter (the default) holds it in
 * the quick filter, Jump in the jump buffer, and a ⌃S session in whichever of the two is on.
 *
 * A tag filter stays in the pane: only the name goes along, since a search has no tags to ask for.
 *
 * The jump buffer is taken whole (read + clear) so the indicator goes and the next keystroke
 * starts fresh. The filter stays on: the search-results pane quick find opens is a listing of
 * its own, and a search that finds nothing should leave the person's filter where it was.
 */

import type { QuickFilterController } from './quick-filter-controller.svelte'
import type { TypeToJumpController } from './type-to-jump-controller.svelte'

export function takeTypedPattern(
  filter: Pick<QuickFilterController, 'split'>,
  jump: Pick<TypeToJumpController, 'buffer' | 'clearJumpState'>,
): string {
  const { name } = filter.split()
  if (name !== '') return name
  const buffer = jump.buffer
  jump.clearJumpState()
  return buffer
}
