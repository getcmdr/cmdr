// Window-management event listeners. Typed `on*` wrappers over
// the `tauri-specta` `events.*` helpers for the `emit_to`-targeted window
// lifecycle events: the MCP `dialog` tool's open/focus/close round-trips, the
// unified `execute-command` menu/cross-window relay, the tab context menu, the
// settings-window self-close, the viewer's word-wrap toggle, Edit-menu, and right-click actions,
// and the viewer's restricted-settings forward.
//
// Payloadless events (unit structs → `type X = null`) wrap a `() => void`
// callback; the rest hand the typed payload through.

import { type UnlistenFn } from '@tauri-apps/api/event'
import { commands, events, type MouseNavDirection, type OpenSettings } from '#lib/ipc/bindings.js'
import { forwardIpc, listenEvent, listenVoidEvent } from './ipc-types'

/**
 * The unified menu / cross-window command relay. Rust's `on_menu_event`, the Dock
 * menu, and the MCP dialog tools emit this to the main window, each naming its
 * `road`; the settings window's License section emits it too (via
 * `emitExecuteCommand`, `road: otherWindow`). `commandId` is a bare
 * string across IPC; the main-window listener narrows it to a registry
 * `CommandId` before dispatching.
 */
export const onExecuteCommand = listenEvent(() => events.executeCommand)

/**
 * Emits an `execute-command` cross-window relay. Used by the settings window's
 * License section to dispatch a command into the main window. Only the main
 * window listens for `execute-command`, so the broadcast reaches exactly it.
 * The `commandId` must stay a valid registry `CommandId` (the main-window
 * listener narrows it; `rust-command-id-drift.test.ts` pins it).
 */
export function emitExecuteCommand(commandId: string): Promise<void> {
  return events.executeCommand.emit({ commandId, road: 'otherWindow' })
}

/**
 * MCP `dialog open settings --section …`: open settings deep-linked to a section.
 *
 * The MCP path always carries a `section`, but the same `open-settings` event is
 * also emitted bare (no payload) to open settings at its default landing section
 * (the E2E `openSettingsWindowViaProd` helper does this). A bare emit delivers a
 * `null` payload, which the typed `OpenSettings` (`{ section: string }`) doesn't
 * model, so the handler receives an optional section and the caller defaults it.
 */
/**
 * Ask the main window to open Settings deep-linked to `section`. For windows that
 * lack window-creation capability (the read-only Keyboard shortcuts help window):
 * the main window owns `openSettingsWindow` and reacts via `onOpenSettings`, so the
 * help window stays minimally privileged (it can't spawn windows itself). Reuses
 * the same `open-settings` channel the MCP `dialog open settings` path uses.
 */
export function requestOpenSettings(section: string): Promise<void> {
  return events.openSettings.emit({ section })
}

export function onOpenSettings(handler: (payload: Partial<OpenSettings>) => void): Promise<UnlistenFn> {
  return events.openSettings.listen((event) => {
    // The generated type says `event.payload` is always `OpenSettings`, but a bare
    // `open-settings` emit (no payload) delivers `null` at runtime, so the guard is real.
    // oxlint-disable-next-line typescript/no-unnecessary-condition -- bare emit yields a null payload the type doesn't model
    handler(event.payload ?? {})
  })
}

/** MCP `dialog open file-viewer`: `path` present → open that file; absent → cursor file. */
export const onOpenFileViewer = listenEvent(() => events.openFileViewer)

/** MCP `dialog focus file-viewer`: `path` present → that file's viewer; absent → the most recent. */
export const onFocusFileViewer = listenEvent(() => events.focusFileViewer)

/** MCP `dialog focus about`: ensure the (soft, overlay) about dialog is visible. */
export const onFocusAbout = listenVoidEvent(() => events.focusAbout)

/** MCP `dialog focus <confirmation>`: focus the main window so the overlay is visible. */
export const onFocusConfirmation = listenVoidEvent(() => events.focusConfirmation)

/** MCP `dialog close file-viewer` (with path): close that file's viewer. */
export const onCloseFileViewer = listenEvent(() => events.closeFileViewer)

/** MCP `dialog close file-viewer` (no path): close every open viewer. */
export const onCloseAllFileViewers = listenVoidEvent(() => events.closeAllFileViewers)

/** MCP `dialog close about`: dismiss the about overlay. */
export const onCloseAbout = listenVoidEvent(() => events.closeAbout)

/** MCP `dialog close <confirmation>`: cancel the open confirmation overlay. */
export const onCloseConfirmation = listenVoidEvent(() => events.closeConfirmation)

/**
 * MCP `dialog close settings`: the settings window listens for this and closes
 * itself. Lives in the settings window's `+page.svelte`.
 */
export const onMcpSettingsClose = listenVoidEvent(() => events.mcpSettingsClose)

/**
 * The View > Word wrap menu item was clicked while a viewer window had focus.
 * Emitted to that specific viewer's label; the viewer window listens.
 */
export const onViewerWordWrapToggled = listenVoidEvent(() => events.viewerWordWrapToggled)

/**
 * The viewer bar's Edit > Copy or Edit > Select all was picked while a viewer window
 * had focus. Emitted to that viewer's label; the viewer runs both itself, because its
 * selection model isn't in the DOM the native selectors reach
 * (`routes/viewer/viewer-menu-actions.ts`).
 */
export const onViewerEditAction = listenEvent(() => events.viewerEditAction)

/**
 * The viewer bar's Go > Back or Go > Forward was picked while a viewer window had focus.
 * Emitted to that viewer's label, which steps its own document history.
 */
export const onViewerHistoryAction = listenEvent(() => events.viewerHistoryAction)

/**
 * The viewer bar's Go > Previous file or Go > Next file was picked while a viewer window had
 * focus. Emitted to that viewer's label, which steps as its keys do.
 */
export const onViewerStepAction = listenEvent(() => events.viewerStepAction)

/** A viewer window stepped to another file of a pane's listing, so the pane's cursor goes along. */
export const onViewerStepped = listenEvent(() => events.viewerStepped)

/**
 * Copy or Select all was picked from the viewer's native right-click menu
 * (`showViewerContextMenu`). Emitted to that viewer's label; unlike the bar's pair, it
 * always acts on the file, never the search box.
 */
export const onViewerContextMenuAction = listenEvent(() => events.viewerContextMenuAction)

/**
 * A queue row asks the main window to show its operation in the progress dialog
 * (the row's "Show" button). Emitted from the queue window, listened for on the
 * main window; only the id travels, because the registry snapshot both windows
 * already receive says everything else about that operation.
 *
 * Fold the queue into the main window as a popup and this collapses to a direct
 * call: same argument, no wire.
 */
export function requestForegroundOperation(operationId: string): Promise<void> {
  return events.foregroundOperation.emit({ operationId })
}

export const onForegroundOperationRequested = listenEvent(() => events.foregroundOperation)

/**
 * Ask the main window to show a folder in its focused pane. Only the main window
 * listens. Two emitters: this wrapper, from the settings window's "Open memory
 * folder" button, and Rust's Dock tile menu, whose bookmark and tab rows carry
 * the clicked path (`src-tauri/src/dock/menu/`).
 *
 * Distinct from `execute-command`, which carries a bare `commandId` and no
 * payload: the path is resolved in Rust (`askCmdrMemoryFolder`) because it moves
 * with the data dir, so it has to travel with the request.
 */
export function requestRevealPath(path: string): Promise<void> {
  return events.revealPath.emit({ path })
}

export const onRevealPath = listenEvent(() => events.revealPath)

/**
 * Rust's Dock tile menu asks the main window to open a favorite (by its bare store
 * id) in the focused pane, the way picking it in the favorites menu does. By id,
 * never by path: an unmounted share's path would resolve onto the boot disk.
 */
export const onOpenFavorite = listenEvent(() => events.openFavorite)

/**
 * The viewer (a restricted-capability window with no store access) forwarded an
 * allowlisted setting write; the main window persists it. Consumed by
 * `restricted-settings-bridge.ts`.
 */
export const onPersistRestrictedSetting = listenEvent(() => events.persistRestrictedSetting)

/**
 * A back / forward navigation gesture (a mouse's X1/X2 side button, or the swipe
 * a Logi Options+ mouse substitutes for it) finished over the main window. macOS
 * only, from the AppKit event monitor in `mouse_nav.rs`, which is the only way
 * either shape arrives there. On Linux the DOM path in `routes/(main)/mouse-nav.ts`
 * reads the buttons straight off the event. Both ends dispatch the same bus command.
 */
export function onMouseNav(handler: (direction: MouseNavDirection) => void): Promise<UnlistenFn> {
  return events.mouseNav.listen((event) => {
    handler(event.payload.direction)
  })
}

/** A question a tool wants put to a person (`crates/cmdr-tools/src/ask.rs`). */
export const onToolAskRequested = listenEvent(() => events.toolAskRequested)

/** Nobody's waiting on that question any more, so it comes down. */
export const onToolAskDismissed = listenEvent(() => events.toolAskDismissed)

/** The person's answer to a question. A stale request id lands nowhere. */
export const answerToolAsk = forwardIpc(() => commands.answerToolAsk)
