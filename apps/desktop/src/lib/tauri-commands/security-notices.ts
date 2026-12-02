// The in-app notice for a refused access attempt (#457).

import { events } from '#lib/ipc/bindings.js'
import { listenEvent } from './ipc-types'

/**
 * ⚠️ Reaches EVERY window. Subscribe from the main window only, or the settings window
 * raises its own copy of the toast.
 */
export const onSecurityNoticeRaised = listenEvent(() => events.securityNoticeRaised)
