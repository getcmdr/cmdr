/** What a house `Menu` row says and draws, shared by its text rows and its color grid's cells. */

import type { MenuItem } from './menu-types'

/**
 * What a row says to assistive tech, top-level and submenu alike (see `MenuItemCheck`). A
 * toggle is a `menuitemcheckbox` whether or not it's on, so VoiceOver says "unchecked" on an
 * off one too, and a choice a `menuitemradio` the same way; both containers qualify as its
 * owner (a top-level row sits in a section's `role="group"` inside the `role="menu"`, a submenu
 * row in the submenu's `role="menu"`, or in a named group there).
 */
export function rowA11y(item: MenuItem<unknown>): {
  role: 'menuitem' | 'menuitemcheckbox' | 'menuitemradio'
  checked: 'true' | 'false' | undefined
  current: 'location' | undefined
} {
  const check = item.check
  if (check?.kind === 'toggle' || check?.kind === 'choice') {
    return {
      role: check.kind === 'toggle' ? 'menuitemcheckbox' : 'menuitemradio',
      checked: check.checked ? 'true' : 'false',
      current: undefined,
    }
  }
  return { role: 'menuitem', checked: undefined, current: check?.kind === 'current' ? 'location' : undefined }
}

/** Whether the row draws its checkmark: an on toggle or choice, or the row you're on. */
export function showsCheckmark(item: MenuItem<unknown>): boolean {
  if (item.check === undefined) return false
  return item.check.kind === 'current' || item.check.checked
}
