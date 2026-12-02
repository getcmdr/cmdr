// Native-menu event listeners (`settings-changed` lives in `settings.ts`).

import { events } from '#lib/ipc/bindings.js'
import { listenEvent } from './ipc-types'

export const onMenuBarRebuilt = listenEvent(() => events.menuBarRebuilt)

export const onViewModeChanged = listenEvent(() => events.viewModeChanged)

export const onMenuSort = listenEvent(() => events.menuSort)

export const onShowSearchResultInFolder = listenEvent(() => events.showSearchResultInFolder)

export const onMediaIndexFolderExclusion = listenEvent(() => events.mediaIndexFolderExclusion)

export const onMediaIndexFolderChoice = listenEvent(() => events.mediaIndexFolderChoice)

export const onOpenWithCopyRefused = listenEvent(() => events.openWithCopyRefused)

export const onOpenWithNotOnThisMac = listenEvent(() => events.openWithNotOnThisMac)

export const onOpenWithNoPlainPath = listenEvent(() => events.openWithNoPlainPath)

export const onOpenWithCopyLaunched = listenEvent(() => events.openWithCopyLaunched)
