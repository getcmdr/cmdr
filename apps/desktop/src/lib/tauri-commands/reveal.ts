// "Reveal in Cmdr": another app's "Show in Finder" landing in our pane.
//
// macOS only, mechanism and all (`src-tauri/src/reveal/`), so each command wrapper swallows
// the missing-command rejection other platforms give and does nothing there.

import { commands, events } from '#lib/ipc/bindings.js'
import type { FinderExtensionStatus, RevealHandlerStatus } from '#lib/ipc/bindings.js'
import { getAppLogger } from '#lib/logging/logger.js'
import { listenEvent, listenVoidEvent } from './ipc-types'

const log = getAppLogger('reveal')

/**
 * Tell the backend this window is listening, so it can hand over any reveal that arrived
 * before the window existed (a cold launch delivers the OS event long before we mount).
 *
 * Returns as soon as the backend has taken the parked paths; the pane move itself runs on
 * the backend's own runtime, over the same `mcp-nav-to-path` channel this window answers.
 * ⚠️ Call it only once the MCP listeners are up.
 */
export async function drainPendingReveals(): Promise<void> {
  try {
    await commands.drainPendingReveals()
  } catch (error) {
    log.debug('Skipping pending-reveal drain: {error}', { error })
  }
}

/**
 * Who currently owns the `NSFileViewer` key — us, nobody, or another app — and whether
 * this copy of Cmdr may take it.
 *
 * Reads through to the OS on every call. ❌ Never cache it in a setting: the key is
 * machine state anyone can change from outside Cmdr, so a stored flag would show a
 * switch that disagrees with the Mac it sits on.
 *
 * `null` where there's nothing to ask: every non-macOS platform, where the command
 * doesn't exist, and a backend that didn't answer. A debug, worktree, or E2E build DOES
 * answer, with the real state and `blockedBy: 'notProductionBuild'`.
 */
export async function getRevealHandlerState(): Promise<RevealHandlerStatus | null> {
  try {
    return await commands.getRevealHandlerState()
  } catch (error) {
    log.debug('Reveal handler state is unavailable: {error}', { error })
    return null
  }
}

/**
 * Take the `NSFileViewer` key, or give it up.
 *
 * Returns the state the OS was left in, not the state that was asked for: another app
 * can hold the key by the time the click lands, and the row has to render the truth.
 * A `blockedBy` answer means the backend refused and touched nothing; `null` means it
 * couldn't be reached, as for `getRevealHandlerState`.
 */
export async function setRevealHandlerEnabled(enabled: boolean): Promise<RevealHandlerStatus | null> {
  try {
    return await commands.setRevealHandlerEnabled(enabled)
  } catch (error) {
    log.debug('Could not set the reveal handler: {error}', { error })
    return null
  }
}

/**
 * Whether the Finder extension is on, and whether this copy may switch it. Reads through to
 * macOS every time. `null` off macOS, and for a backend that didn't answer.
 */
export async function getFinderExtensionStatus(): Promise<FinderExtensionStatus | null> {
  try {
    return await commands.getFinderExtensionStatus()
  } catch (error) {
    log.debug('Finder extension status is unavailable: {error}', { error })
    return null
  }
}

/** Switch the Finder extension. Returns the state macOS was left in, like `getFinderExtensionStatus`. */
export async function setFinderExtensionEnabled(enabled: boolean): Promise<FinderExtensionStatus | null> {
  try {
    return await commands.setFinderExtensionEnabled(enabled)
  } catch (error) {
    log.debug('Could not switch the Finder extension: {error}', { error })
    return null
  }
}

export const onRevealDelivered = listenVoidEvent(() => events.revealDelivered)

export const onRevealNotShown = listenEvent(() => events.revealNotShown)

export const onRevealTabsDropped = listenEvent(() => events.revealTabsDropped)
