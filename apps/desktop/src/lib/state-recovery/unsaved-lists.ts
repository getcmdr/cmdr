/**
 * The notice that a change to a list the person built didn't save (#1502), so an add, a rename, or a
 * removal never vanishes at the next launch without a word.
 *
 * The backend keeps the change pending and answers what's unsaved right now
 * (`crates/cmdr-state-recovery/src/unsaved.rs`). This module makes the toasts match that answer, at
 * start and on every `unsaved-lists-changed`: a new change shows one, and a change that landed since
 * closes it. The toast's "Try again" writes the pending change once more.
 *
 * ⚠️ **Main window only.** The nudge reaches every window; `routes/(main)/window-services.ts` is
 * what scopes it.
 */

import type { UnlistenFn } from '@tauri-apps/api/event'
import type { SavedList, UnsavedList } from '#lib/ipc/bindings.js'
import { getAppLogger } from '#lib/logging/logger.js'
import { getUnsavedLists, onUnsavedListsChanged } from '#lib/tauri-commands/index.js'
import { addToast, dismissToast } from '#lib/ui/toast/index.js'
import UnsavedListToastContent from './UnsavedListToastContent.svelte'

const log = getAppLogger('stateRecovery')

/** The change each list's toast was raised for. It outlives a "Dismiss", so that change stays closed. */
const announced = new Map<SavedList, number>()

/** Numbers the asks, so an answer that a later one overtook is dropped. */
let latestAsk = 0

const toastIdOf = (list: SavedList): string => `unsaved-list:${list}`

/** Shows one list's unsaved change. One toast per LIST: a newer change replaces it in place. */
export function announceUnsavedList(unsaved: UnsavedList): void {
  addToast(UnsavedListToastContent, {
    id: toastIdOf(unsaved.list),
    level: 'warn',
    dismissal: 'persistent',
    props: { unsaved },
  })
}

async function refresh(): Promise<void> {
  const ask = ++latestAsk
  let unsavedLists: UnsavedList[]
  try {
    unsavedLists = await getUnsavedLists()
  } catch (error) {
    // The backend keeps them, so the next nudge tries again.
    log.warn("Couldn't fetch the lists whose save didn't land: {error}", { error })
    return
  }
  if (ask !== latestAsk) return
  for (const list of [...announced.keys()]) {
    if (unsavedLists.some((unsaved) => unsaved.list === list)) continue
    announced.delete(list)
    dismissToast(toastIdOf(list))
  }
  for (const unsaved of unsavedLists) {
    if (announced.get(unsaved.list) === unsaved.serial) continue
    announced.set(unsaved.list, unsaved.serial)
    announceUnsavedList(unsaved)
  }
}

let unlisten: UnlistenFn | null = null

/** Start listening, then show what's already unsaved. Call once at app init, from the main window only. */
export async function startUnsavedListNotices(): Promise<void> {
  if (unlisten) return
  unlisten = await onUnsavedListsChanged(() => {
    void refresh()
  })
  await refresh()
}

export function stopUnsavedListNotices(): void {
  if (!unlisten) return
  unlisten()
  unlisten = null
  announced.clear()
}
