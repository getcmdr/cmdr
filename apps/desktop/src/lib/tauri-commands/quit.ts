// The quit gate's IPC surface (`src-tauri/src/quit/`).

import { commands, events } from '#lib/ipc/bindings.js'
import { forwardIpc, listenEvent, listenVoidEvent } from './ipc-types'

export type { QuitAnswer, QuitRequested } from '#lib/ipc/bindings.js'

export const quitConfirm = forwardIpc(() => commands.quitConfirm)

export const quitCancel = forwardIpc(() => commands.quitCancel)

/** ❌ Never `exit()` from `@tauri-apps/plugin-process`: it skips the gate. */
export const quitApp = forwardIpc(() => commands.quitApp)

/** ❌ Never `relaunch()` from `@tauri-apps/plugin-process`: on macOS `open -n` leaves a second Dock icon. */
export const relaunchApp = forwardIpc(() => commands.relaunchApp)

export const onQuitRequested = listenEvent(() => events.quitRequested)

export const onQuitCalledOff = listenVoidEvent(() => events.quitCalledOff)
