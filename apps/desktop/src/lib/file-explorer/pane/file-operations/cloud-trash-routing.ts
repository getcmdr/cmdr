import { trashRoutingForPaths } from '#lib/tauri-commands/index.js'
import { getAppLogger } from '#lib/logging/logger.js'
import type { CloudOnlineOnlyExtent } from '#lib/file-operations/delete/delete-dialog-utils.js'
import type { TrashRouting } from '#lib/ipc/bindings.js'

const log = getAppLogger('fileExplorer')

/**
 * Whether these items hold online-only content in a cloud-storage folder, which
 * makes a trash the wrong thing to run: macOS would download every evicted file
 * just to put it in a folder the person is about to empty.
 *
 * The recognition itself is the backend's (`crates/cmdr-operations/src/delete/cloud_trash.rs`):
 * it's all-or-nothing across the selection, it resolves symlinks first, and it's
 * deliberately narrow. ❌ Don't re-derive any of it here.
 *
 * `folderMayHoldOnlineOnly` says the answer isn't final: a selected FOLDER can't
 * carry the flag itself, so only the confirmation dialog's own scan walk can find
 * one inside. The dialog waits on that walk before it confirms.
 *
 * A question that can't be answered (the IPC threw, the backend timed out on a
 * hung mount) keeps the OS trash and its typed refusal.
 */
export async function cloudOnlineOnlyRouting(sourcePaths: string[]): Promise<{
  onlineOnly: CloudOnlineOnlyExtent | null
  folderMayHoldOnlineOnly: boolean
}> {
  try {
    const answer = await trashRoutingForPaths(sourcePaths)
    return {
      onlineOnly: ONLINE_ONLY_EXTENT_BY_ROUTING[answer.routing],
      folderMayHoldOnlineOnly: answer.folderMayHoldOnlineOnly,
    }
  } catch (error) {
    log.warn('trashRoutingForPaths threw, keeping the trash. error={error}', {
      error,
    })
    return NO_ONLINE_ONLY
  }
}

/** Exhaustive by construction: a new routing variant is a compile error here
 *  rather than a banner that silently stops appearing. */
const ONLINE_ONLY_EXTENT_BY_ROUTING: Record<TrashRouting, CloudOnlineOnlyExtent | null> = {
  trash: null,
  permanentDeleteAllOnlineOnly: 'all',
  permanentDeleteMixedOnlineOnly: 'mixed',
}

/** What every "we couldn't ask" path answers: today's behavior, the OS trash. */
export const NO_ONLINE_ONLY = { onlineOnly: null, folderMayHoldOnlineOnly: false } as const
