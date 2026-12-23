/**
 * Where a keystroke goes once a file pane has focus. `DualPaneExplorer` forwards
 * every `keydown` here; this decides whether the pane consumes it and, if so,
 * which handler runs.
 *
 * The order is the contract:
 * 1. an active inline rename swallows everything (the editor owns the keyboard),
 * 2. a share's mount on a server's share list, and the network and search-results
 *    views, take the whole event,
 * 3. open / browse inside / open in default app / parent (Enter, ⌘↓, ⇧⏎,
 *    Backspace, ⌘↑) run above the view-mode split, so every view gets them,
 * 4. the Selection dialog's bare `+` / `-`,
 * 5. the six selection commands,
 * 6. whatever is left goes to the Brief or Full cursor handler.
 *
 * The classifiers themselves live in siblings (`selection-dialog-keys.ts`,
 * `selection-keys.ts`, `cursor-nav-keys.ts`); this module owns the routing and
 * the `preventDefault` / `stopPropagation` calls that go with each arm.
 */

import type { FileEntry } from '../../types'
import type { ViewMode } from '#lib/app-status-store.js'
import type { CommandId } from '#lib/commands/index.js'
import { classifySelectionDialogKey } from './selection-dialog-keys'
import { classifySelectionKey } from './selection-keys'
import { eventMatchesCommand } from '#lib/shortcuts/index.js'
import { claimKey } from '#lib/shortcuts/claim-key.js'
import { maybeShowQuickLookHint } from '../../quick-look/quick-look-hint'
import { cancelClickToRename } from '../../rename/rename-activation'

export interface PaneKeyRouterDeps {
  getRenameActive: () => boolean
  /**
   * A share's mount (its wait, its refusal, or its sign-in sheet) on a server's share list:
   * answers whether it owns the keyboard right now (`share-mount.svelte.ts`). It claims
   * `share.back` and leaves every other key dead, ❌ never the hidden list's.
   */
  handleShareMountKeyDown: (event: KeyboardEvent) => boolean
  /** The error screen's scroll keys: answers whether it took this one. False while none is up. */
  handleErrorScreenKeyDown: (event: KeyboardEvent) => boolean
  getIsSearchResultsView: () => boolean
  getViewMode: () => ViewMode
  /** Whether the synthetic `..` row exists (no parent to go to without it). */
  getHasParent: () => boolean
  /** The entry the cursor sits on, read off the active list view. */
  getEntryUnderCursor: () => FileEntry | undefined
  /**
   * Runs the kind's trailing action row when the cursor is on it (`trailing-row-pane.ts`),
   * answering whether it did. Enter there runs it, ❌ never falls through to a cursor move.
   */
  activateTrailingRow?: () => boolean
  /** Forward to the search-results pane's key handling. */
  handleSearchResultsKeyDown: (event: KeyboardEvent) => void
  handleBriefModeKeys: (event: KeyboardEvent) => void
  handleFullModeKeys: (event: KeyboardEvent) => void
  /** Open an entry exactly like Enter does (navigate in, or hand to the OS). */
  openEntry: (entry: FileEntry) => void
  /** Browse inside (⌘↓): step into anything browsable, else open it like Enter. */
  browseInside: (entry: FileEntry) => void
  /** Open in app (⇧⏎), whatever the Enter setting says. */
  openInDefaultApp: (entry: FileEntry) => void
  navigateToParent: () => void
  /** Bubble a high-level command id out of the pane (the Selection dialog). */
  onCommand?: (commandId: CommandId) => void
  toggleSelectionAtCursor: () => void
  toggleSelectionAndMoveDown: () => void
  selectAll: () => void
  deselectAll: () => void
  invertSelection: () => void
  /** Add every row of the cursor row's kind; async, so the router fires and forgets. */
  selectSameKind: () => void
  /** End the mouse Shift+click anchor gesture. */
  clearRangeState: () => void
}

/** Whether a key event carries any modifier, so it's never a bare key another handler owns. */
function holdsAnyModifier(e: KeyboardEvent): boolean {
  return e.metaKey || e.ctrlKey || e.altKey || e.shiftKey
}

export interface PaneKeyRouter {
  handleKeyDown: (event: KeyboardEvent) => void
  handleKeyUp: (event: KeyboardEvent) => void
}

export function createPaneKeyRouter(deps: PaneKeyRouterDeps): PaneKeyRouter {
  /**
   * Bare `+` / `-` open the Selection dialog. Dispatch lives at the pane keyboard
   * level (not menu-driven on macOS, since menu accelerators always carry ⌘). The
   * pure classifier in `selection-dialog-keys.ts` pins the exact event filter: no
   * `metaKey` / `altKey` / `ctrlKey`; `shiftKey` is intentionally NOT filtered
   * (Shift+= on US QWERTY produces `event.key === '+'`).
   */
  function handleSelectionDialogKey(e: KeyboardEvent): boolean {
    const action = classifySelectionDialogKey(e)
    if (!action) return false
    claimKey(e)
    deps.onCommand?.(action === 'open-add' ? 'selection.selectFiles' : 'selection.deselectFiles')
    return true
  }

  // The keys come from the registry (`classifySelectionKey`), so they stay
  // customizable and the match is exact — ⇧Space is Quick Look and ⌥⌘A is Ask
  // Cmdr, neither touches the selection. Every arm stops propagation so the
  // document-level dispatcher doesn't re-fire the same command (its cases there
  // exist for the palette and MCP).
  function handleSelectionKeys(e: KeyboardEvent): boolean {
    const command = classifySelectionKey(e)
    if (!command) return false

    claimKey(e)

    switch (command) {
      case 'selection.toggle':
        deps.toggleSelectionAtCursor()
        // Finder-convert education: the first time the user presses Space
        // in the file list, explain that Cmdr uses Space for selection and
        // ⇧Space for Quick Look. The selection toggle above still applies
        // normally — the toast is purely additive. Subsequent presses are
        // no-ops (the helper reads its own "shown once" persisted flag).
        maybeShowQuickLookHint()
        break
      case 'selection.toggleAndDown':
        deps.toggleSelectionAndMoveDown()
        break
      case 'selection.selectAll':
        deps.selectAll()
        break
      case 'selection.deselectAll':
        deps.deselectAll()
        break
      case 'selection.invert':
        deps.invertSelection()
        break
      case 'selection.selectSameKind':
        deps.selectSameKind()
        break
    }
    return true
  }

  /**
   * Open / parent keys, view-independent (handled before the Brief/Full split).
   * Returns true if the key was consumed.
   *
   * - Enter → open the entry under the cursor (its Enter setting decides an archive).
   * - ⌘↓ / ⌃PgDown → Browse inside (Finder's ⌘↓, mirror of ⌘↑): step into an archive
   *   whatever its Enter setting says, else open like Enter.
   * - ⇧⏎ → Open in app, whatever the Enter setting says.
   * - Backspace / ⌘↑ → go to the parent directory.
   *
   * Every key resolves against the registry (`eventMatchesCommand`), so they follow a
   * rebind and match the whole combo. ⌘Backspace therefore falls out naturally: it's
   * `file.delete`'s combo, not `nav.parent`'s, so it passes through to the document
   * dispatcher and deletes.
   *
   * `claimKey` is load-bearing on EVERY handled combo, bare keys included: all four
   * commands are Tier 1, so their combos sit in the document dispatch map and a key that
   * keeps bubbling runs the command a second time (⌘↑ → grandparent, Enter / ⌘↓ →
   * double-open). Bare Enter is the one that bites hardest: it WINS the combo globally,
   * and `nav.open`'s handler re-sends Enter into this pane, so one Enter on a Google
   * Drive file opened two browser tabs. A second OS open is invisible for a file whose
   * app reuses its window, which is why this hid for so long. See
   * `#lib/shortcuts/claim-key.ts`.
   */
  function handleOpenOrParentKey(e: KeyboardEvent): boolean {
    if (eventMatchesCommand(e, 'nav.open')) return runOpenKey(e, deps.openEntry, true)
    if (eventMatchesCommand(e, 'nav.browseInside')) return runOpenKey(e, deps.browseInside, true)
    // A trailing action row ("Load more") has no file to hand an app, so the key does nothing there.
    if (eventMatchesCommand(e, 'nav.openInDefaultApp')) return runOpenKey(e, deps.openInDefaultApp, false)

    if (eventMatchesCommand(e, 'nav.parent') && deps.getHasParent()) {
      claimKey(e)
      deps.navigateToParent()
      return true
    }

    return false
  }

  /**
   * One open-family key: the trailing action row when `runsTrailingRow` and the cursor is on it,
   * else `act` on the cursor's entry. With nothing to act on, a MODIFIED key (⌘↓, ⇧⏎,
   * `Ctrl+PageDown`) is swallowed so it can't fall through to a cursor move or the document
   * dispatcher; bare Enter falls through.
   */
  function runOpenKey(e: KeyboardEvent, act: (entry: FileEntry) => void, runsTrailingRow: boolean): boolean {
    if (runsTrailingRow && deps.activateTrailingRow?.()) {
      claimKey(e)
      return true
    }
    const entry = deps.getEntryUnderCursor()
    if (entry) {
      claimKey(e)
      act(entry)
      return true
    }
    if (holdsAnyModifier(e)) {
      claimKey(e)
      return true
    }
    return false
  }

  function handleKeyDown(e: KeyboardEvent): void {
    // When rename is active, suppress all app-level shortcuts.
    // The InlineRenameEditor handles its own keyboard events via stopPropagation.
    // This guard handles any edge cases where events still bubble.
    if (deps.getRenameActive()) return

    // Any keyboard action cancels a pending click-to-rename timer
    cancelClickToRename()

    // A mount running, its refusal, or its sign-in sheet replaced the share list's rows.
    if (deps.handleShareMountKeyDown(e)) return
    if (deps.handleErrorScreenKeyDown(e)) return

    // Search-results pane: route Enter to the cursor row's activation, arrow keys
    // through the SearchResultsView's setCursorIndex. The view embeds FullList but
    // owns its own bind ref; FilePane's `fullListRef` doesn't apply here. The
    // cursor state itself still lives on `cursorIndex` so we can clamp uniformly.
    if (deps.getIsSearchResultsView()) {
      deps.handleSearchResultsKeyDown(e)
      return
    }

    // Open (Enter / ⌘↓) and parent (Backspace / ⌘↑) — handled above the
    // view-mode split so every view gets them. See `handleOpenOrParentKey`.
    if (handleOpenOrParentKey(e)) return

    // Bare `+` / `-` open the Selection dialog (Total Commander parity).
    if (handleSelectionDialogKey(e)) return

    // Handle selection keys
    if (handleSelectionKeys(e)) return

    // Delegate to view-mode-specific handler
    if (deps.getViewMode() === 'brief') {
      deps.handleBriefModeKeys(e)
    } else {
      deps.handleFullModeKeys(e)
    }
  }

  // Terminates the mouse Shift+click anchor gesture so the next gesture starts
  // fresh. A keyboard Shift run survives it, so ⇧↓, let go, ⇧↑ still steps back.
  function handleKeyUp(e: KeyboardEvent): void {
    if (e.key === 'Shift') {
      deps.clearRangeState()
    }
  }

  return { handleKeyDown, handleKeyUp }
}
