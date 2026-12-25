// `cmdr://settings/…` links from outside Cmdr (`src-tauri/src/settings_link/`), on every OS.

import { commands, events } from '#lib/ipc/bindings.js'
import { getAppLogger } from '#lib/logging/logger.js'
import { listenEvent } from './ipc-types'

const log = getAppLogger('settings')

/** A link asked for Settings. Its `settingId` passed the backend's shape check and nothing else. */
export const onOpenSettingsLink = listenEvent(() => events.openSettingsLink)

/**
 * Tell the backend this window hears links, so it hands over the one that arrived before the
 * window existed. ⚠️ Call it only once `onOpenSettingsLink` is subscribed.
 */
export async function drainPendingSettingsLink(): Promise<void> {
  try {
    await commands.drainPendingSettingsLink()
  } catch (error) {
    log.warn("Couldn't tell the backend this window hears settings links: {error}", { error })
  }
}
