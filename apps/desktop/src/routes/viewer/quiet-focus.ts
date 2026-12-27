/**
 * Focus a viewer mode takes for itself, without the keyboard-focus ring.
 *
 * Each mode focuses its scroll region once it shows, so the arrows and Page keys scroll it.
 * WebKit matches `:focus-visible` for a programmatic `focus()` that follows a key press (the
 * `0`–`3` that switched modes), which painted a window-sized accent ring (#761). A view's ring
 * rule reads `:focus-visible:not([data-quiet-focus])`; the mark lives until the next blur, so a
 * later Tab focus rings as usual. `focusVisible: false` alone isn't enough: older macOS WebKits
 * (the minimum is 10.15) ignore it.
 */

import { isTextInputFocused } from '#lib/utils/text-input-focus.js'

export const QUIET_FOCUS_ATTRIBUTE = 'data-quiet-focus'

function clearQuietFocus(this: HTMLElement): void {
  this.removeAttribute(QUIET_FOCUS_ATTRIBUTE)
}

export function focusQuietly(el: HTMLElement, options: FocusOptions = {}): void {
  el.setAttribute(QUIET_FOCUS_ATTRIBUTE, '')
  el.addEventListener('blur', clearQuietFocus, { once: true })
  el.focus({ ...options, focusVisible: false })
  // No focus means no blur to clear the mark, and a stale one would hide a later Tab ring.
  if (document.activeElement !== el) {
    el.removeEventListener('blur', clearQuietFocus)
    clearQuietFocus.call(el)
  }
}

/** An open menu, the menu bar on the keyboard, or an open picker's list. */
const MENU_SELECTOR = '[role="menubar"], [data-command-menu], [role="listbox"][data-state="open"]'

/**
 * Focuses `el` for a load that ended, unless the person got there first: a file can take a while
 * to open, and by then they may be in a menu (which closes when focus leaves it) or typing in the
 * search box. A menu gives focus back to where it was, the viewer's container unless they had moved
 * on, so a view inside the container takes it from there.
 */
export function focusWhenFree(el: HTMLElement | undefined): void {
  if (!el) return
  if (!isTextInputFocused() && !document.activeElement?.closest(MENU_SELECTOR)) {
    focusQuietly(el)
    return
  }
  const container = el.closest('.viewer-container')
  if (!container || container === el) return
  container.addEventListener(
    'focus',
    () => {
      if (el.isConnected) focusQuietly(el)
    },
    { once: true },
  )
}
