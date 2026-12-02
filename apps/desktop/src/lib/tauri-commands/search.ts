// Search IPC commands: typed wrappers for the backend search engine.

import { type UnlistenFn } from '@tauri-apps/api/event'
import { commands, events } from '#lib/ipc/bindings.js'
import type { PrepareResult } from './ipc-types'
import { forwardIpc, listenEvent, throwIpcError, unwrapIpc, unwrapVoidIpc } from './ipc-types'
import type { HistoryEntry, TranslateResult } from '#lib/ipc/bindings.js'

/** `volumeId` defaults to the boot volume. */
export async function prepareSearchIndex(volumeId: string | null = null): Promise<PrepareResult> {
  const res = await commands.prepareSearchIndex(volumeId)
  if (res.status === 'error') throwIpcError(res.error)
  return res.data
}

export const searchFiles = unwrapIpc(() => commands.searchFiles)

/** Callers go through `#lib/search/snapshot-sort.svelte.ts` rather than here directly. */
export const sortSearchResults = forwardIpc(() => commands.sortSearchResults)

export const searchFilesStreaming = unwrapIpc(() => commands.searchFilesStreaming)

export const cancelSearch = unwrapIpc(() => commands.cancelSearch)

export const isSearchRunLive = forwardIpc(() => commands.isSearchRunLive)

export const onSearchProgress = listenEvent(() => events.searchProgress)

export const onSearchComplete = listenEvent(() => events.searchComplete)

export const onSearchCancelled = listenEvent(() => events.searchCancelled)

export const onSearchError = listenEvent(() => events.searchError)

/** Starts the idle timer for index eviction and stops every live search except `keepRunId`. */
export async function releaseSearchIndex(keepRunId: string | null = null): Promise<void> {
  const res = await commands.releaseSearchIndex(keepRunId)
  if (res.status === 'error') throwIpcError(res.error)
}

export async function translateSearchQuery(
  naturalQuery: string,
  currentType: boolean | null = null,
): Promise<TranslateResult> {
  const res = await commands.translateSearchQuery(naturalQuery, currentType)
  if (res.status === 'error') throwIpcError(res.error)
  return res.data
}

export const parseSearchScope = forwardIpc(() => commands.parseSearchScope)

export const getSystemDirExcludes = forwardIpc(() => commands.getSystemDirExcludes)

export function onSearchIndexReady(handler: (volumeId: string, entryCount: number) => void): Promise<UnlistenFn> {
  return events.searchIndexReady.listen((event) => {
    handler(event.payload.volumeId, event.payload.entryCount)
  })
}

export async function getRecentSearches(limit: number | null = null): Promise<HistoryEntry[]> {
  return commands.getRecentSearches(limit)
}

export async function addRecentSearch(entry: HistoryEntry, maxCount: number | null = null): Promise<void> {
  const res = await commands.addRecentSearch(entry, maxCount)
  if (res.status === 'error') throwIpcError(res.error)
}

export const removeRecentSearch = unwrapVoidIpc(() => commands.removeRecentSearch)

export const clearRecentSearches = unwrapVoidIpc(() => commands.clearRecentSearches)

export const applyRecentSearchesMaxCount = unwrapVoidIpc(() => commands.applyRecentSearchesMaxCount)
