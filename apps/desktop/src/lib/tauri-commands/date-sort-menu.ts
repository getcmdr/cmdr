import { commands, events } from '#lib/ipc/bindings.js'
import type { SortColumn } from '#lib/file-explorer/types.js'
import type { MenuAnchor } from './file-actions'
import { listenEvent, throwIpcError } from './ipc-types'
import { popContextMenu } from './in-page-menus'

/**
 * Shows a file list header's native Sort by popup over `pane`. `anchor` is viewport CSS px
 * (`null` opens at the pointer). The pick arrives later as `onDateSortMenuPick`.
 */
export async function showDateSortMenu(
  pane: 'left' | 'right',
  requested: SortColumn | null,
  anchor: MenuAnchor | null,
): Promise<void> {
  await popContextMenu({ menu: 'dateSort', pane, requested, anchor }, async () => {
    const res = await commands.showDateSortMenu(pane, requested, anchor)
    if (res.status === 'error') throwIpcError(res.error)
  })
}

export const onDateSortMenuPick = listenEvent(() => events.dateSortMenuPick)
