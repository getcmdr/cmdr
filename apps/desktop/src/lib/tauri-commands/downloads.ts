// Downloads watcher event listeners and commands.

import { commands, events } from '#lib/ipc/bindings.js'
import { forwardIpc, listenEvent, listenVoidEvent } from './ipc-types'

export const onDownloadDetected = listenEvent(() => events.downloadDetected)

export const onGlobalShortcutFired = listenVoidEvent(() => events.globalShortcutFired)

// Passthroughs: callers branch on the typed `Result`/error discriminant directly.

export const downloadsWatcherStatus = forwardIpc(() => commands.downloadsWatcherStatus)

export const goToLatestDownload = forwardIpc(() => commands.goToLatestDownload)

export const setGlobalGoToLatestShortcut = forwardIpc(() => commands.setGlobalGoToLatestShortcut)

export const recheckDownloadsWatcherGate = forwardIpc(() => commands.recheckDownloadsWatcherGate)
