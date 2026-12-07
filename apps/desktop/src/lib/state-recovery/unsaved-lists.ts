/**
 * The notice that a saved-server list's save didn't land (#1502), so a person's add, rename, or
 * removal never vanishes at the next launch without a word.
 *
 * The backend keeps the change pending and queues one `UnsavedList` per list
 * (`src-tauri/src/network/server_list_unsaved.rs`); this module drains the queue at start and on
 * every `unsaved-list-queued` nudge, like `state-recovery.ts`. The toast's "Try again" writes the
 * pending change once more.
 *
 * ⚠️ **Main window only.** The nudge reaches every window; `routes/(main)/window-services.ts` is
 * what scopes it.
 */

import type { UnlistenFn } from '@tauri-apps/api/event'
import type { UnsavedList } from '#lib/ipc/bindings.js'
import { getAppLogger } from '#lib/logging/logger.js'
import { onUnsavedListQueued, takeUnsavedLists } from '#lib/tauri-commands/index.js'
import { addToast } from '#lib/ui/toast/index.js'
import UnsavedListToastContent from './UnsavedListToastContent.svelte'

const log = getAppLogger('stateRecovery')

/**
 * Shows one list's unsaved change. One toast per LIST: a second failed save of the same list
 * replaces it in place, since "Try again" writes the list's latest change either way.
 */
export function announceUnsavedList(unsaved: UnsavedList): void {
  addToast(UnsavedListToastContent, {
    id: `unsaved-list:${unsaved.list}`,
    level: 'warn',
    dismissal: 'persistent',
    props: { unsaved },
  })
}

async function drain(): Promise<void> {
  let unsavedLists: UnsavedList[]
  try {
    unsavedLists = await takeUnsavedLists()
  } catch (error) {
    // The queue keeps them, so the next nudge tries again.
    log.warn("Couldn't fetch the lists whose save didn't land: {error}", { error })
    return
  }
  for (const unsaved of unsavedLists) {
    announceUnsavedList(unsaved)
  }
}

let unlisten: UnlistenFn | null = null

/** Start listening, then show what's already queued. Call once at app init, from the main window only. */
export async function startUnsavedListNotices(): Promise<void> {
  if (unlisten) return
  unlisten = await onUnsavedListQueued(() => {
    void drain()
  })
  await drain()
}

export function stopUnsavedListNotices(): void {
  if (!unlisten) return
  unlisten()
  unlisten = null
}
