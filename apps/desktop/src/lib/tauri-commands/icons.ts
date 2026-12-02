// Icon fetching and cache management

import { commands, type CustomFolderIconId } from '#lib/ipc/bindings.js'
import { forwardIpc } from './ipc-types'

export type { CustomFolderIconId }

export const getIcons = forwardIpc(() => commands.getIcons)

export const refreshDirectoryIcons = forwardIpc(() => commands.refreshDirectoryIcons)

export const getCustomFolderIconIds = forwardIpc(() => commands.getCustomFolderIconIds)

export const clearExtensionIconCache = forwardIpc(() => commands.clearExtensionIconCache)

export const clearDirectoryIconCache = forwardIpc(() => commands.clearDirectoryIconCache)
