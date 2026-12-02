// "Go to path" (⌘G) commands: resolving typed input against a pane's base dir,
// and the persisted recent-paths list the dialog renders.

import { commands } from '#lib/ipc/bindings.js'
import { fromUserInput } from '#lib/path/grammar.js'
import { forwardIpc } from './ipc-types'

/**
 * Normalizes Windows `C:\Users` input via `fromUserInput`; caller switches on the typed `kind` discriminant.
 */
export function resolveGoToPath(input: string, baseDir: string) {
  return commands.resolveGoToPath(fromUserInput(input), baseDir)
}

export const getRecentPaths = forwardIpc(() => commands.getRecentPaths)

/** Caller checks the typed `Result` before refreshing its mirror. */
export const addRecentPath = forwardIpc(() => commands.addRecentPath)

export const removeRecentPath = forwardIpc(() => commands.removeRecentPath)
