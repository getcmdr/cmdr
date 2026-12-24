/**
 * Top-level keyboard + focus event routing for the dual-pane explorer, lifted out
 * of `DualPaneExplorer`. These are the handlers bound on the explorer container
 * (`onkeydown` / `onkeyup` / `onfocusin`); they own no state, they route events
 * to the focused pane and enforce the focus guard.
 *
 * `handleKeyDown` dispatch order is load-bearing:
 *   0. A bare Enter or Escape while an F5/F6 waits for its rows goes to that press, which
 *      hands it to the transfer dialog once it opens (`pending-press-keys.ts`). First, so
 *      neither opens the selected files nor cancels anything behind the press.
 *   1. A key pressed on pane chrome (`pane-chrome.ts`) stays there: Escape goes back
 *      to the list, arrows/Home/End move between the controls, and nothing reaches
 *      the pane or type-to-jump. Enter and Space keep their default (activate the button).
 *   2. Escape while loading, or while a re-sort or a tag filter waits for tags → cancel it (and swallow the key).
 *   3. A header menu (volume switcher or favorites) open on either pane → swallow
 *      (the panes behind it stay inert, Fix E). The menu itself already caught what
 *      it wanted.
 *   4. Type-to-jump intercept → route printable keys into the active pane's buffer
 *      BEFORE any shortcut sees them. Once a jump is active the captured set
 *      widens to any printable key (L9 — mirror of `pane-commands.routePanelKey`).
 *      Reset keys clear the buffer and fall through. `handleKeyUp` ends a held
 *      Backspace's claim (`releaseTypingKey`).
 *   5. Otherwise forward to the focused pane's `handleKeyDown`.
 */

import { focusActivePane } from '../active-pane-focus'
import { cancelCountInPane } from '../listing/folder-size-count'
import { isTextInputTarget } from '#lib/utils/text-input-focus.js'
import { claimKey } from '#lib/shortcuts/claim-key.js'
import { isPaneChromeTarget, movePaneChromeFocus } from '../chrome/pane-chrome'
import { releaseTypingKey, routeTypingKey } from '../type-to-jump/type-to-jump-keys'
import type { FilePaneAPI } from '../types'
import type { PendingPressKeys } from '../file-operations/pending-press-keys'

export interface KeyDispatchDeps {
  getPaneRef: (pane: 'left' | 'right') => FilePaneAPI | undefined
  getFocusedPane: () => 'left' | 'right'
  getContainerElement: () => HTMLElement | undefined
  /** The Enter or Escape a waiting F5/F6 press holds for its dialog. */
  pendingPressKeys: PendingPressKeys
}

export interface KeyDispatch {
  handleKeyDown: (e: KeyboardEvent) => void
  handleKeyUp: (e: KeyboardEvent) => void
  handleFocusGuard: (e: FocusEvent) => void
}

/** True if the key went to a text-entry control (rename, search dialog, login form, etc.). */
export function isTypingInInput(e: KeyboardEvent): boolean {
  return isTextInputTarget(e.target)
}

export function createKeyDispatch(deps: KeyDispatchDeps): KeyDispatch {
  /**
   * SWALLOWS every key from the panes while a header menu — the volume switcher or the
   * favorites menu — is open on either one (⌥F1/⌥F2 can open one on the non-focused pane,
   * so we scan both).
   *
   * ❗ No routing: both are a house `Menu`, which catches keys on its own document-level
   * CAPTURE listener before this handler runs, and stops the ones it uses. What reaches
   * here is what the menu deliberately let through — the inline favorite-rename
   * `<input>`'s keystrokes — and those must still never move the pane cursor behind it.
   */
  function swallowedByHeaderMenu(): boolean {
    return (
      (deps.getPaneRef('left')?.isHeaderMenuOpen() ?? false) || (deps.getPaneRef('right')?.isHeaderMenuOpen() ?? false)
    )
  }

  function handleEscapeDuringLoading(): boolean {
    const paneRef = deps.getPaneRef(deps.getFocusedPane())
    // A re-sort or a tag filter held for tags ("Reading tags…") is cancelable like a load: the
    // listing is settled, so `isLoading` doesn't see it, but Esc has to reach it.
    if (paneRef?.isLoading() || paneRef?.getSortHold().active || paneRef?.isFilterHeld()) {
      paneRef.handleCancelLoading()
      return true
    }
    return false
  }

  /**
   * Keeps DOM focus on the focused pane's list (`focusActivePane`). Inputs (rename,
   * network login) and dialog content are exempt. The dialog exemption is load-bearing:
   * the rename dialogs mount INSIDE FilePane, and without it this guard yanks focus off
   * the dialog overlay while `use:trapFocus` pulls it back — an endless focus ping-pong
   * of microtasks that starves the event loop and freezes the whole webview (pinned by
   * the "rename to existing name is rejected on MTP" E2E). Focus containment inside a
   * dialog is the trap's job, not this guard's; the exemption also makes the dialogs'
   * buttons keyboard-reachable.
   *
   * Pane chrome (`pane-chrome.ts`) is exempt too, so "keyboard focus follows the VoiceOver
   * cursor" can rest on a path segment and `pane.focusControls` can put focus there. A click
   * doesn't focus a button in WKWebView, so mouse use never leaves focus on chrome.
   *
   * Everything else lands on the focused pane's list:
   * - Focus already on it stays (`focus()` on the focused element is a no-op, no event).
   * - Focus on the container moves to the list when the pane shows one, so every container
   *   focuser converges there; with no list the container stays the home.
   * - Anything else (the OTHER pane's list, Full view's `.full-list` scroller that a click on
   *   empty space focuses) is bounced to it.
   */
  function handleFocusGuard(e: FocusEvent): void {
    const target = e.target as HTMLElement
    if (
      target instanceof HTMLInputElement ||
      target instanceof HTMLTextAreaElement ||
      target instanceof HTMLSelectElement ||
      target.isContentEditable ||
      target.closest('[role="dialog"], [role="alertdialog"]') !== null ||
      isPaneChromeTarget(target)
    )
      return
    if (target === deps.getContainerElement()) {
      deps.getPaneRef(deps.getFocusedPane())?.focusList()
      return
    }
    focusActivePane(deps)
  }

  /**
   * Esc while folder sizes are being calculated stops the count (Total Commander's
   * Esc). Not while renaming: there Esc cancels the rename. True when it stopped one.
   */
  function stopFolderSizeCount(): boolean {
    const pane = deps.getPaneRef(deps.getFocusedPane())
    if (!pane || pane.isRenaming()) return false
    return cancelCountInPane(pane.getListingId())
  }

  /**
   * A key pressed on pane chrome. The document dispatcher already leaves Enter, Space, the
   * arrows, and Home/End to the control (`paneChromeOwnsKey`); `Tab` and modifier shortcuts
   * go on to it untouched. Escape is the way back to the list.
   */
  function handleChromeKeyDown(e: KeyboardEvent): void {
    if (e.key === 'Escape' && !e.metaKey && !e.ctrlKey && !e.altKey && !e.shiftKey) {
      claimKey(e)
      focusActivePane(deps)
      return
    }
    if (movePaneChromeFocus(e)) claimKey(e)
  }

  function handleKeyDown(e: KeyboardEvent): void {
    if (deps.pendingPressKeys.hold(e)) {
      claimKey(e)
      return
    }

    if (isPaneChromeTarget(e.target)) {
      handleChromeKeyDown(e)
      return
    }

    // ESC during loading = cancel and go back
    if (e.key === 'Escape' && handleEscapeDuringLoading()) {
      e.preventDefault()
      return
    }

    // A header menu owns the keyboard while it's open
    if (swallowedByHeaderMenu()) {
      return
    }

    if (e.key === 'Escape' && stopFolderSizeCount()) {
      e.preventDefault()
      return
    }

    // Typing intercept (type-to-jump or the quick filter, per the pane's
    // mode): route printable letters/digits into the active pane before any
    // other shortcut sees them. Once a jump or filter is ACTIVE, the captured
    // set widens to every printable key, so `-`, Space, etc. extend it instead
    // of firing their own single-char command. The rules, shared with
    // `pane-commands.ts` `routePanelKey` (landmine L9): `routeTypingKey`.
    const activePaneRef = deps.getPaneRef(deps.getFocusedPane())
    if (activePaneRef && !isTypingInInput(e) && routeTypingKey(activePaneRef, e)) {
      e.preventDefault()
      e.stopPropagation()
      return
    }

    // Forward arrow keys and Enter to the focused pane
    activePaneRef?.handleKeyDown(e)
  }

  function handleKeyUp(e: KeyboardEvent): void {
    const activePaneRef = deps.getPaneRef(deps.getFocusedPane())
    // A released Backspace ends its hold's claim, wherever focus went meanwhile.
    if (activePaneRef) releaseTypingKey(activePaneRef, e)
    if (isPaneChromeTarget(e.target)) return
    // Forward to the focused pane for range selection finalization
    activePaneRef?.handleKeyUp(e)
  }

  return { handleKeyDown, handleKeyUp, handleFocusGuard }
}
