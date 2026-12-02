// State-recovery queue drain and notification (`src-tauri/src/state_recovery/`).

import { commands, events } from '#lib/ipc/bindings.js'
import { forwardIpc, listenVoidEvent } from './ipc-types'

export const takeStateRecoveries = forwardIpc(() => commands.takeStateRecoveries)

/** ⚠️ Reaches EVERY window. Subscribe from the main window only. */
export const onStateRecoveryQueued = listenVoidEvent(() => events.stateRecoveryQueued)
