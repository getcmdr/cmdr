// Quick Look event listeners (`events.quickLookKey` / `events.quickLookClosed`).

import { events } from '#lib/ipc/bindings.js'
import { listenEvent, listenVoidEvent } from './ipc-types'

export const onQuickLookKey = listenEvent(() => events.quickLookKey)

export const onQuickLookClosed = listenVoidEvent(() => events.quickLookClosed)
