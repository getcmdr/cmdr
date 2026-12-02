// Native system notifications (sending one, and whether macOS will show it)

import { commands } from '#lib/ipc/bindings.js'
import type { NotificationPermission } from '#lib/ipc/bindings.js'
import { getAppLogger } from '#lib/logging/logger.js'
import { forwardIpc } from './ipc-types'

const log = getAppLogger('notifications')

/**
 * Whether macOS will show Cmdr's notifications right now. Cheap (one XPC
 * round-trip), so callers ask per send. A backend that can't answer reads as
 * `unknown`, which callers treat as "send and let macOS decide".
 */
export async function getNotificationPermission(): Promise<NotificationPermission> {
  try {
    return await commands.getNotificationPermission()
  } catch (e) {
    log.debug("Couldn't ask about notification permission: {error}", { error: e })
    return 'unknown'
  }
}

/** Feature code calls `sendMacosNotification` in `#lib/notifications`. */
export const showNotification = forwardIpc(() => commands.showNotification)
