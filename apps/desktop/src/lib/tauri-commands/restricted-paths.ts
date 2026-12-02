// Restricted-paths event listener (`events.restrictedPathsChanged`).

import { events } from '#lib/ipc/bindings.js'
import { listenEvent } from './ipc-types'

export const onRestrictedPathsChanged = listenEvent(() => events.restrictedPathsChanged)
