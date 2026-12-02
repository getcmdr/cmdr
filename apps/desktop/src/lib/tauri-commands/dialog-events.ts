// Window-management event listeners and cross-window relays over `tauri-specta` `events.*`.

import { type UnlistenFn } from '@tauri-apps/api/event'
import { commands, events, type MouseNavDirection, type OpenSettings } from '#lib/ipc/bindings.js'
import { forwardIpc, listenEvent, listenVoidEvent } from './ipc-types'

/**
 * The unified menu / cross-window command relay. `commandId` is a bare string across IPC;
 * the main-window listener narrows it to a registry `CommandId` before dispatching.
 */
export const onExecuteCommand = listenEvent(() => events.executeCommand)

/**
 * Emits an `execute-command` cross-window relay into the main window.
 * `commandId` must stay a valid registry `CommandId` (`rust-command-id-drift.test.ts`).
 */
export function emitExecuteCommand(commandId: string): Promise<void> {
  return events.executeCommand.emit({ commandId, road: 'relay' })
}

/**
 * Ask the main window to open Settings deep-linked to `section` (for windows lacking
 * window-creation capability, e.g. the Keyboard shortcuts help window).
 */
export function requestOpenSettings(section: string): Promise<void> {
  return events.openSettings.emit({ section })
}

export function onOpenSettings(handler: (payload: Partial<OpenSettings>) => void): Promise<UnlistenFn> {
  return events.openSettings.listen((event) => {
    // The generated type says `event.payload` is always `OpenSettings`, but a bare
    // `open-settings` emit (no payload) delivers `null` at runtime, so the guard is real.
    // eslint-disable-next-line @typescript-eslint/no-unnecessary-condition -- bare emit yields a null payload the type doesn't model
    handler(event.payload ?? {})
  })
}

export const onOpenFileViewer = listenEvent(() => events.openFileViewer)

export const onFocusFileViewer = listenEvent(() => events.focusFileViewer)

export const onFocusAbout = listenVoidEvent(() => events.focusAbout)

export const onFocusConfirmation = listenVoidEvent(() => events.focusConfirmation)

export const onCloseFileViewer = listenEvent(() => events.closeFileViewer)

export const onCloseAllFileViewers = listenVoidEvent(() => events.closeAllFileViewers)

export const onCloseAbout = listenVoidEvent(() => events.closeAbout)

export const onCloseConfirmation = listenVoidEvent(() => events.closeConfirmation)

export const onMcpSettingsClose = listenVoidEvent(() => events.mcpSettingsClose)

export const onViewerWordWrapToggled = listenVoidEvent(() => events.viewerWordWrapToggled)

export const onViewerEditAction = listenEvent(() => events.viewerEditAction)

export const onViewerHistoryAction = listenEvent(() => events.viewerHistoryAction)

export const onViewerContextMenuAction = listenEvent(() => events.viewerContextMenuAction)

export function requestForegroundOperation(operationId: string): Promise<void> {
  return events.foregroundOperation.emit({ operationId })
}

export const onForegroundOperationRequested = listenEvent(() => events.foregroundOperation)

export function requestRevealPath(path: string): Promise<void> {
  return events.revealPath.emit({ path })
}

export const onRevealPath = listenEvent(() => events.revealPath)

export const onOpenFavorite = listenEvent(() => events.openFavorite)

export const onPersistRestrictedSetting = listenEvent(() => events.persistRestrictedSetting)

export function onMouseNav(handler: (direction: MouseNavDirection) => void): Promise<UnlistenFn> {
  return events.mouseNav.listen((event) => {
    handler(event.payload.direction)
  })
}

export const onToolAskRequested = listenEvent(() => events.toolAskRequested)

export const onToolAskDismissed = listenEvent(() => events.toolAskDismissed)

export const answerToolAsk = forwardIpc(() => commands.answerToolAsk)
