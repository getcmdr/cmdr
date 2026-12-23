/**
 * Presentation glue for the Enter-behavior popup (the Browse | Open | Configure menu shown
 * when an archive/bundle is set to Ask). The decision logic is the pure
 * `archive-enter-policy.ts`; this file only builds the menu's section, resolves where to
 * anchor it, and picks the row highlighted on open.
 */

import type { PlacementRect } from '#lib/ui/anchored-placement.js'
import type { MenuSection } from '#lib/ui/menu-types.js'
import { tString } from '#lib/intl/messages.svelte.js'
import type { EnterAction } from './archive-enter-policy'

/** The menu's item values (also what a pick resolves to). */
export type EnterMenuChoice = 'browse' | 'open' | 'configure'

/** One unheaded section holding the three rows, in order: browse, open, the settings deep-link. */
export function buildEnterMenuSections(): MenuSection[] {
  return [
    {
      id: 'enter',
      items: [
        { value: 'browse', label: tString('fileExplorer.archiveEnterMenu.browse') },
        { value: 'open', label: tString('fileExplorer.archiveEnterMenu.open') },
        { value: 'configure', label: tString('fileExplorer.archiveEnterMenu.configure') },
      ],
    },
  ]
}

/**
 * The row highlighted when the menu opens. When a format resolves to `open` we lead with
 * Open; otherwise we lead with Browse (the headline action and the safe default for an `ask`
 * format, which has no browse/open preference of its own).
 */
export function enterMenuHighlight(action: EnterAction): EnterMenuChoice {
  return action === 'open' ? 'open' : 'browse'
}

/**
 * The viewport rect to hang the menu off: the cursor row, top to bottom, so the menu opens below
 * the row or above it and never covers it. Its left edge sits a bit in from the row's, which is
 * where the menu starts. The row is found by its `is-under-cursor` class within the pane (❌ never
 * `aria-selected`, which marks MARKED rows). Falls back to the pane's center, then to the origin,
 * each as a rect with no size: both only when the row can't be located, which shouldn't happen for
 * a real Enter.
 */
export function enterMenuAnchor(paneEl: HTMLElement | null): PlacementRect {
  const row = paneEl?.querySelector('.file-entry.is-under-cursor')
  if (row) {
    const { left, top, right, bottom } = row.getBoundingClientRect()
    return { left: left + 16, top, right, bottom }
  }
  if (paneEl) {
    const rect = paneEl.getBoundingClientRect()
    const x = rect.left + rect.width / 2
    const y = rect.top + rect.height / 2
    return { left: x, top: y, right: x, bottom: y }
  }
  return { left: 0, top: 0, right: 0, bottom: 0 }
}
