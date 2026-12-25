/**
 * The notice that an item has a name again which a batch rename had left hidden: Cmdr quit, or the
 * drive went, while the item waited under a private name for another to give up its own.
 *
 * The backend gives it a name (`crates/cmdr-operations/src/in_flight_sweep_parked.rs`) and queues
 * one `RenamedItemBack` each (`src-tauri/src/operations_host/renamed_items_back.rs`). Most turn up
 * during launch, before this window exists, so this module drains the queue at start and again on
 * every nudge. A taken item is gone from the queue, so each is told once.
 *
 * ⚠️ **Main window only.** The nudge reaches every window; `routes/(main)/window-services.ts` is
 * what scopes it.
 */

import type { UnlistenFn } from '@tauri-apps/api/event'
import type { RenamedItemBack } from '#lib/ipc/bindings.js'
import { tString } from '#lib/intl/messages.svelte.js'
import { getAppLogger } from '#lib/logging/logger.js'
import { onRenamedItemsBackQueued, takeRenamedItemsBack } from '#lib/tauri-commands/index.js'
import { addToast } from '#lib/ui/toast/index.js'

const log = getAppLogger('fileOperations')

let announced = 0

/** The one sentence about `item`: that it's back, or the name it has instead. */
function noticeText({ nameBefore, nameNow }: RenamedItemBack): string {
  return nameNow === nameBefore
    ? tString('fileOperations.leftovers.renamedItemIsBack', { name: nameNow })
    : tString('fileOperations.leftovers.renamedItemHasNewName', { nameBefore, nameNow })
}

async function drain(): Promise<void> {
  let items: RenamedItemBack[]
  try {
    items = await takeRenamedItemsBack()
  } catch (error) {
    // The queue keeps them, so the next nudge or window start tries again.
    log.warn("Couldn't fetch the items a rename had left hidden: {error}", { error })
    return
  }
  for (const item of items) {
    // It stays until dismissed: at launch nobody may be looking yet, and it's said once.
    addToast(noticeText(item), {
      level: 'info',
      dismissal: 'persistent',
      id: `renamed-item-back-${String(announced++)}`,
    })
  }
}

/** Starts listening, then says what launch found. Returns the unsubscribe. */
export async function startRenamedItemsBackNotices(): Promise<UnlistenFn> {
  const unlisten = await onRenamedItemsBackQueued(() => {
    void drain()
  })
  await drain()
  return unlisten
}
