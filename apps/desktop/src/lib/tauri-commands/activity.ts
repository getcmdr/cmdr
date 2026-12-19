// The Activity window's IPC surface: the merged, paged history of what Ask Cmdr and outside AI
// clients decided, read, and wrote (backend: `src-tauri/src/agent/activity/`).

import { commands, events } from '#lib/ipc/bindings.js'
import { listenEvent, unwrapIpc } from './ipc-types'

/**
 * One page of the activity history, newest first, strictly after `before` (`null` = from the
 * newest). A store that won't open comes back named in `unavailable`, never as a rejection.
 */
export const getActivityPage = unwrapIpc(() => commands.getActivityPage)

/**
 * Subscribe to "the activity history moved" (`{ store }`, no path or content). It reaches every
 * window; the Activity window refetches on it.
 */
export const onActivityChanged = listenEvent(() => events.activityChanged)
