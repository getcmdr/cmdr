import { commands } from '#lib/ipc/bindings.js'
import { forwardIpc } from './ipc-types'

/** Uses the running app’s resolved log directory, including dev/worktree overrides. */
export const getDebugLogPath = forwardIpc(() => commands.getDebugLogPath)
