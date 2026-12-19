// Background mode's IPC surface (`src-tauri/src/background/`): the first-close sheet's two
// answers, a window saying it's ready, and start at login.

import { commands, events } from '#lib/ipc/bindings.js'
import type { LoginItemState } from '#lib/ipc/bindings.js'
import { getAppLogger } from '#lib/logging/logger.js'
import { listenVoidEvent } from './ipc-types'

export type { LoginItemState } from '#lib/ipc/bindings.js'

const log = getAppLogger('background')

/** Subscribe to the main window's first close in background mode: put the one-time sheet up. */
export const onBackgroundCloseAsked = listenVoidEvent(() => events.backgroundCloseAsked)

/** The sheet is up. Without this within two seconds, the backend closes the window anyway. */
export async function backgroundCloseSheetShown(): Promise<void> {
  try {
    await commands.backgroundCloseSheetShown()
  } catch (e) {
    log.warn("Couldn't tell the backend the close note is up: {error}", { error: e })
  }
}

/** The person answered the sheet: `true` quits Cmdr (through the quit gate), `false` closes the
 *  window and leaves Cmdr running. A lost answer still closes: the backend's two-second timer. */
export async function backgroundCloseSheetAnswered(quit: boolean): Promise<void> {
  try {
    await commands.backgroundCloseSheetAnswered(quit)
  } catch (e) {
    log.warn("Couldn't send the close note's answer: {error}", { error: e })
  }
}

/** The main window's listeners are up. After a rebuild (background mode), tools act again and
 *  whatever the menu bar item asked for meanwhile runs. Harmless on a first launch. */
export async function backgroundMainReady(): Promise<void> {
  try {
    await commands.backgroundMainReady()
  } catch (e) {
    log.debug("Couldn't tell the backend the window is ready: {error}", { error: e })
  }
}

/** Whether Cmdr starts at login, from the OS. A backend that can't answer reads as
 *  `unavailable`, which greys the switch rather than showing a guess. */
export async function getOpenAtLogin(): Promise<LoginItemState> {
  try {
    return await commands.getOpenAtLogin()
  } catch (e) {
    log.warn("Couldn't ask whether Cmdr opens at login: {error}", { error: e })
    return 'unavailable'
  }
}

/** Turns start at login on or off and answers the state the OS reports afterward, or `null`
 *  when the OS refused (the caller re-reads, so the switch shows the truth). */
export async function setOpenAtLogin(enabled: boolean): Promise<LoginItemState | null> {
  try {
    const result = await commands.setOpenAtLogin(enabled)
    if (result.status === 'ok') return result.data
    log.warn("Couldn't change whether Cmdr opens at login: {error}", { error: result.error })
    return null
  } catch (e) {
    log.warn("Couldn't change whether Cmdr opens at login: {error}", { error: e })
    return null
  }
}
