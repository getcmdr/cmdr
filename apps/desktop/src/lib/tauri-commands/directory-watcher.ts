// Directory-watcher event listeners (`events.directoryDiff` / `events.directoryDeleted`).

import { type UnlistenFn } from '@tauri-apps/api/event'
import { events } from '#lib/ipc/bindings.js'
import type { DirectoryDiff } from '#lib/file-explorer/types.js'
import { listenEvent } from './ipc-types'

/**
 * Casts the generated payload to the FE `DirectoryDiff` (whose `entry` carries FE-only
 * fields and `?`-optionals), matching `getFileRange`.
 */
export function onDirectoryDiff(handler: (payload: DirectoryDiff) => void): Promise<UnlistenFn> {
  return events.directoryDiff.listen((event) => {
    handler(event.payload as DirectoryDiff)
  })
}

export const onDirectoryDeleted = listenEvent(() => events.directoryDeleted)
