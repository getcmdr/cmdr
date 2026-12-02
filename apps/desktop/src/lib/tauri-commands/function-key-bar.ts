import { commands, events } from '#lib/ipc/bindings.js'
import { listenVoidEvent, throwIpcError } from './ipc-types'
import { popContextMenu } from './in-page-menus'

/** Shows the function key bar's context menu, native or in-page by the platform (`popContextMenu`). */
export async function showFunctionKeyBarContextMenu(): Promise<void> {
  await popContextMenu({ menu: 'functionKeyBar' }, async () => {
    const res = await commands.showFunctionKeyBarContextMenu()
    if (res.status === 'error') throwIpcError(res.error)
  })
}

export const onFunctionKeyBarHideRequested = listenVoidEvent(() => events.functionKeyBarHideRequested)
