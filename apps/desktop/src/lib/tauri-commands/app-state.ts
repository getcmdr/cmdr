// App-level state: MCP pane state, dialog tracking, menu context, window lifecycle

import { invoke } from '@tauri-apps/api/core'
import {
  commands,
  type PaneFileEntry,
  type PaneState,
  type RequestedSort,
  type SelectedRows,
  type ServicesSelection,
  type ShowReason,
} from '#lib/ipc/bindings.js'
import type { ToggleableColumn } from '#lib/file-explorer/views/full-list-column-model.js'
import type { SameKindTarget } from '#lib/file-explorer/selection/select-same-kind.js'
import type { TrashUndoTarget } from '#lib/file-operations/delete/trash-undo.js'
import type { OperationGate } from '#lib/ui/dialog-registry.js'
import { hasCapability } from '#lib/platform/index.js'
import { forwardIpc, unwrapVoidIpc } from './ipc-types'

export type { PaneFileEntry, PaneState, RequestedSort, SelectedRows, ServicesSelection }

// ============================================================================
// MCP pane state
// ============================================================================

/**
 * Update left pane state for MCP context tools.
 */
export const updateLeftPaneState = forwardIpc(() => commands.updateLeftPaneState)

/**
 * Update right pane state for MCP context tools.
 */
export const updateRightPaneState = forwardIpc(() => commands.updateRightPaneState)

/**
 * Update focused pane for MCP context tools.
 */
export const updateFocusedPane = forwardIpc(() => commands.updateFocusedPane)

/**
 * Update tab list for a pane (for MCP state reporting).
 */
export const updatePaneTabs = forwardIpc(() => commands.updatePaneTabs)

/** Updates the File menu "Pin tab" / "Unpin tab" label based on active tab state. */
export async function updatePinTabMenu(isPinned: boolean): Promise<void> {
  // eslint-disable-next-line cmdr/no-raw-tauri-invoke -- generic <R: Runtime> command, excluded from specta bindings (see the `ipc.rs` manifest)
  await invoke('update_pin_tab_menu', { isPinned })
}

/**
 * Makes the Select menu's "Select all of the same kind" item say what it would select right now.
 *
 * `target` is the focused pane's cursor row, from `#lib/file-explorer/selection/same-kind-target.svelte`
 * (which is also the only caller: it debounces the pushes). `null` is a row with no kind, and
 * restores the neutral label. Rust renders the words from `menu_t`, so ❌ never pass a composed
 * string here.
 */
export async function updateSelectSameKindMenu(target: SameKindTarget | null): Promise<void> {
  // eslint-disable-next-line cmdr/no-raw-tauri-invoke -- generic <R: Runtime> command, excluded from specta bindings (see the `ipc.rs` manifest)
  await invoke('update_select_same_kind_menu', { target })
}

/**
 * Greys out (or restores) the native menu items that would START a file operation.
 *
 * ⚠️ Chrome, never the guard: a disabled item's accelerator still fires. Driven by
 * `routes/(main)/menu-operation-gate.svelte.ts`; the refusals live elsewhere.
 */
export async function setFileOperationsBlocked(blocked: boolean): Promise<void> {
  // eslint-disable-next-line cmdr/no-raw-tauri-invoke -- generic over Runtime; not in typed bindings
  await invoke('set_file_operations_blocked', { blocked })
}

/**
 * Tells the native menu which commands the main window's dialog gate refuses right now, so it greys
 * those items out and reverts a refused click on its two check items. An empty list restores them.
 *
 * Driven by `routes/(main)/menu-dialog-gate.svelte.ts`; the refusals themselves live in the dispatch core.
 */
export async function setCommandsRefusedOverDialog(commandIds: string[]): Promise<void> {
  // eslint-disable-next-line cmdr/no-raw-tauri-invoke -- generic over Runtime; not in typed bindings
  await invoke('set_commands_refused_over_dialog', { commandIds })
}

/**
 * Greys out Edit > "Undo move to trash" for `null` (nothing to undo), or enables it and makes it name
 * what it would put back. `#lib/file-operations/delete/trash-undo.ts` is the only caller. Rust renders
 * the words from `menu_t`, so ❌ never pass a composed string here.
 */
export async function updateUndoTrashMenu(target: TrashUndoTarget | null): Promise<void> {
  // eslint-disable-next-line cmdr/no-raw-tauri-invoke -- generic <R: Runtime> command, excluded from specta bindings (see the `ipc.rs` manifest)
  await invoke('update_undo_trash_menu', { target })
}

/** Enables or disables the Tab menu "Reopen closed tab" item based on whether the focused pane's closed-tab stack has entries. */
export async function setReopenClosedTabEnabled(enabled: boolean): Promise<void> {
  // eslint-disable-next-line cmdr/no-raw-tauri-invoke -- generic over Runtime; not in typed bindings
  await invoke('set_reopen_closed_tab_enabled', { enabled })
}

/**
 * Greys out the menu items whose commands mean nothing where the focused pane is (the full set; an
 * empty one restores them all).
 *
 * ⚠️ Chrome, never the guard: a disabled item's accelerator still fires. Driven by
 * `#lib/file-explorer/pane/volume/focused-pane-availability.svelte.ts`; each command's handler
 * keeps its own refusal.
 */
export async function setCommandsUnavailableHere(commandIds: string[]): Promise<void> {
  // eslint-disable-next-line cmdr/no-raw-tauri-invoke -- generic over Runtime; not in typed bindings
  await invoke('set_commands_unavailable_here', { commandIds })
}

// ============================================================================
// Dialog tracking
// ============================================================================

/**
 * Notify backend that a soft (overlay) dialog opened.
 *
 * `SoftDialogId`, not `string`: this is the seam a dialog can slip through
 * untyped (`OnboardingWizard` calls it directly, never via `ModalDialog`), and an
 * unregistered id would leave MCP's "available dialogs" resource blind to it.
 */
export const notifyDialogOpened = forwardIpc(() => commands.notifyDialogOpened)

/** Notify backend that a soft (overlay) dialog closed. */
export const notifyDialogClosed = forwardIpc(() => commands.notifyDialogClosed)

/**
 * Register all known soft dialog types with the backend, for the MCP "available
 * dialogs" resource and for the gate that refuses an MCP file operation while a
 * dialog is up.
 *
 * `whileOpen` is declared once, per dialog, in `#lib/ui/dialog-registry.ts`; this
 * ships the verdict across so Rust never keeps a second opinion about it. The call
 * also clears the backend's open-dialog list, since startup means nothing is on
 * screen yet.
 */
export async function registerKnownDialogs(
  dialogs: readonly { id: string; description?: string; whileOpen: OperationGate }[],
): Promise<void> {
  await commands.registerKnownDialogs(
    dialogs.map((d) => ({
      id: d.id,
      description: d.description ?? null,
      blocksOperations: d.whileOpen.blocks,
    })),
  )
}

// ============================================================================
// Menu context and view settings
// ============================================================================

/**
 * Updates the global menu context (used by app-level File menu).
 * @param path - Absolute path to the file.
 * @param filename - Name of the file.
 */
export async function updateMenuContext(path: string, filename: string): Promise<void> {
  // eslint-disable-next-line cmdr/no-raw-tauri-invoke -- generic <R: Runtime> command, excluded from specta bindings (see the `ipc.rs` manifest)
  await invoke('update_menu_context', { path, filename })
}

/**
 * Pushes what `Cmdr > Services` acts on: the focused pane's selection, or its
 * cursor row when nothing is selected.
 *
 * Only where the OS has a Services menu (`servicesMenu`, macOS), so this is a no-op elsewhere and
 * the caller doesn't have to know. Selected ROWS travel as listing indices rather
 * than resolved paths, so a select-all over a huge folder stays cheap; the backend
 * reads the paths out of the listing cache only when a service asks. See
 * `apps/desktop/src-tauri/src/services_menu/CLAUDE.md`.
 */
export async function updateServicesSelection(selection: ServicesSelection): Promise<void> {
  if (!hasCapability('servicesMenu')) return
  await commands.updateServicesSelection(selection)
}

/**
 * Activates the menu for the window that just gained focus. On macOS this swaps
 * the app-level menu bar (main ↔ viewer) and enables/disables file-scoped items;
 * on Linux it only toggles the item enabled state (per-window menus already exist).
 *
 * Call with "main" when the main file explorer has focus, "viewer" when a file
 * viewer window has focus, and "other" when Settings or another window has focus.
 */
export async function activateWindowMenu(kind: 'main' | 'viewer' | 'other'): Promise<void> {
  // eslint-disable-next-line cmdr/no-raw-tauri-invoke -- generic over Runtime; not in typed bindings
  await invoke('activate_window_menu', { kind })
}

/**
 * Mirrors the `listing.showHiddenFiles` setting onto the native View menu's
 * CheckMenuItem. Called from `settings-applier.ts` on every change, whoever made
 * it. Does not emit `settings-changed` (that would bounce a menu click straight
 * back at the FE). Safe before the menu is built (no-op if uninitialized).
 *
 * The reverse direction (a menu click, or the MCP `toggle_hidden` tool, which
 * Rust routes through `toggle_hidden_files`) arrives as `settings-changed` and
 * is handled in `routes/(main)/listener-setup.ts`.
 */
export async function syncMenuShowHidden(checked: boolean): Promise<void> {
  // eslint-disable-next-line cmdr/no-raw-tauri-invoke -- generic <R: Runtime> command, excluded from specta bindings (see the `ipc.rs` manifest)
  await invoke('sync_menu_show_hidden', { checked })
}

/**
 * Mirrors the `appearance.menuBar` setting onto View > Show menu bar's check, which only a
 * page draws (Windows and Linux). Called from `settings-applier.ts` at startup and on every
 * change, whoever made it. A pick of the row runs `view.toggleMenuBar`, whose setting write lands
 * back here; nothing comes back from Rust.
 */
export async function syncMenuShowMenuBar(checked: boolean): Promise<void> {
  // eslint-disable-next-line cmdr/no-raw-tauri-invoke -- generic <R: Runtime> command, excluded from specta bindings (see the `ipc.rs` manifest)
  await invoke('sync_menu_show_menu_bar', { checked })
}

/**
 * One-way push of the focused pane's "Automatic column widths" state onto View > Automatic column
 * widths' check. Its only writer is `pane/full-columns-menu-sync.svelte.ts`; whether the row is
 * enabled is the focused-pane gate's (`pane/volume/focused-pane-availability.svelte.ts`).
 */
export async function updateAutoColumnWidthsMenu(checked: boolean): Promise<void> {
  // eslint-disable-next-line cmdr/no-raw-tauri-invoke -- generic <R: Runtime> command, excluded from specta bindings (see the `ipc.rs` manifest)
  await invoke('update_auto_column_widths_menu', { checked })
}

/**
 * One-way push of the focused tab's visible Full-view columns onto View > Columns' checks
 * (and the header popup's). Same writer and gate as `updateAutoColumnWidthsMenu`.
 */
export async function updateVisibleColumnsMenu(columns: ToggleableColumn[]): Promise<void> {
  // eslint-disable-next-line cmdr/no-raw-tauri-invoke -- generic <R: Runtime> command, excluded from specta bindings (see the `ipc.rs` manifest)
  await invoke('update_visible_columns_menu', { columns })
}

/**
 * Pushes the full View menu state to the backend: which pane is active and the
 * current view mode of each pane. The backend updates check states on all four
 * per-pane items, and migrates the keyboard accelerator (⌘1/⌘2 by default) to
 * the active pane's pair if focus changed.
 *
 * Call on initial mount, focus change, swap, and after any view-mode change
 * (palette, MCP, menu click round-trip).
 */
export async function updateViewModeMenu(
  activePane: 'left' | 'right',
  leftMode: 'full' | 'brief',
  rightMode: 'full' | 'brief',
): Promise<void> {
  // eslint-disable-next-line cmdr/no-raw-tauri-invoke -- generic <R: Runtime> command, excluded from specta bindings (see the `ipc.rs` manifest)
  await invoke('update_view_mode_menu', { activePane, leftMode, rightMode })
}

/**
 * Checks View > Sort by's column and order for the sort the focused pane ASKED for, or nothing for
 * `null` (a search pane in its ranked order). The only caller is `pane/sorting/sort-menu-sync.svelte.ts`.
 */
export const updateSortMenu = forwardIpc(() => commands.updateSortMenu)

// ============================================================================
// Window lifecycle
// ============================================================================

/**
 * Why the main window is being shown, which decides whether the show also brings Cmdr to the
 * front. `ShowReason` in `commands/window_ordering.rs` holds the rationale for each.
 */
export type MainWindowShowReason = ShowReason

/**
 * Shows the main window. Call it when the frontend is ready, to avoid a white flash.
 *
 * A `'launch'` show also activates Cmdr, because macOS won't do that on its own: showing a window
 * doesn't make its app the active one, so a launch that isn't already frontmost (every relaunch
 * from the update toast, for one) would otherwise appear behind whatever is. A `'repaint-repair'`
 * show leaves the front position alone.
 */
export async function showMainWindow(reason: MainWindowShowReason): Promise<void> {
  // eslint-disable-next-line cmdr/no-raw-tauri-invoke -- generic <R: Runtime> command, excluded from specta bindings (see the `ipc.rs` manifest)
  await invoke('show_main_window', { reason })
}

/**
 * Tells the backend whether the main window can be seen (`document.visibilityState`), so the idle
 * work that exists only to redraw it (the disk-space stream, listing size refreshes) can hold while
 * it can't. See `src-tauri/src/main_window_visibility.rs`.
 */
export const setMainWindowVisible = forwardIpc(() => commands.setMainWindowVisible)

/**
 * E2E-only: orders the labeled window behind everything without focusing it, so
 * a test run's child windows don't pop in front of the developer's work. No-op
 * outside E2E (the backend gates on `CMDR_E2E_MODE`). The caller is
 * `orderChildWindowToBackInE2e` in `#lib/app-mode`, which has the full rationale.
 */
export async function orderWindowToBack(label: string): Promise<void> {
  // eslint-disable-next-line cmdr/no-raw-tauri-invoke -- generic <R: Runtime> command, excluded from typed bindings (see the `ipc.rs` manifest)
  await invoke('order_window_to_back', { label })
}

/** Returns the saved rect for a child window label, or `null` if no entry exists. */
export const getChildWindowRect = forwardIpc(() => commands.getChildWindowRect)

/** Saves the rect for a child window label. Called from the child windows' move/resize listeners. */
export const setChildWindowRect = forwardIpc(() => commands.setChildWindowRect)

/**
 * Slides a child window out, hides it, then destroys it a moment later. Call it through
 * `closeSelfWindow` (`#lib/child-window-close`) rather than directly; that module says why the
 * wait is in Rust.
 */
export const closeChildWindow = forwardIpc(() => commands.closeChildWindow)

/**
 * Shows a child window that was created hidden, sliding it in on macOS. Call it through
 * `#lib/child-window-show`; a no-op on a window that's already up.
 */
export const showChildWindow = forwardIpc(() => commands.showChildWindow)

/**
 * Brings an already-open child window to the front, restoring it if it's minimized or hidden.
 * The Settings, Keyboard shortcuts, and queue openers call it when their window exists. It runs in
 * Rust because `setFocus()` silently does nothing on a minimized or hidden window.
 */
export const raiseChildWindow = forwardIpc(() => commands.raiseChildWindow)

/** Updates the menu accelerator for a command, called when a keyboard shortcut is changed. */
export const updateMenuAccelerator = unwrapVoidIpc(() => commands.updateMenuAccelerator)

/**
 * Tells Rust which language the UI speaks, so the native menu bar, the window
 * title, and the already-running alert follow the webview.
 *
 * `language` is the RAW `appearance.language` setting: a catalog tag, or
 * `'system'` to follow the OS. Rust rebuilds the menu bar only when its own
 * answer moves, so calling this with an unchanged value is free.
 */
export async function setUiLanguage(language: string): Promise<void> {
  // eslint-disable-next-line cmdr/no-raw-tauri-invoke -- generic <R: Runtime> command, excluded from typed bindings (see the `ipc.rs` manifest)
  await invoke('set_ui_language', { language })
}
