import { commands, events } from '#lib/ipc/bindings.js'
import type { SortColumn } from '#lib/file-explorer/types.js'
import type { MenuAnchor } from './file-actions'
import { listenEvent, throwIpcError } from './ipc-types'
import { popContextMenu } from './in-page-menus'

/**
 * Shows a file list header's native Sort by popup over `pane`: Date modified, Date created,
 * and Date added, `requested` checked, then, where `autoColumnWidths` isn't `null` (a file
 * pane's Full view), the "Auto set column widths" check in that state. `anchor` is where the chevron opens it (viewport CSS
 * px); `null` opens it at the pointer, for a right-click. Native or in-page by the platform
 * (`popContextMenu`). Resolves once the menu closes (`popup()` blocks in Rust until then); the
 * pick arrives later as `onDateSortMenuPick`.
 */
export async function showDateSortMenu(
  pane: 'left' | 'right',
  requested: SortColumn | null,
  autoColumnWidths: boolean | null,
  anchor: MenuAnchor | null,
): Promise<void> {
  await popContextMenu({ menu: 'dateSort', pane, requested, autoColumnWidths, anchor }, async () => {
    const res = await commands.showDateSortMenu(pane, requested, autoColumnWidths, anchor)
    if (res.status === 'error') throwIpcError(res.error)
  })
}

/**
 * A date picked from a header's Sort by popup, with the pane the menu opened over. Emitted
 * by `on_menu_event` after `popup()` returns, since muda queues the `MenuEvent`.
 */
export const onDateSortMenuPick = listenEvent(() => events.dateSortMenuPick)

/** The header popup's "Auto set column widths" check was picked, with the pane the menu opened over. */
export const onAutoColumnWidthsPick = listenEvent(() => events.autoColumnWidthsPick)
