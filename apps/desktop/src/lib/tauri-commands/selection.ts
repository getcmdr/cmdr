// Selection dialog IPC commands: typed wrappers around the Rust backend.

import { commands } from '#lib/ipc/bindings.js'
import { throwIpcError, unwrapVoidIpc } from './ipc-types'
import type { SelectionHistoryEntry, SelectionTranslateResult } from '#lib/ipc/bindings.js'

export async function translateSelectionQuery(
  prompt: string,
  sampleNames: string[],
  currentType: boolean | null = null,
): Promise<SelectionTranslateResult> {
  const res = await commands.translateSelectionQuery(prompt, sampleNames, currentType)
  if (res.status === 'error') throwIpcError(res.error)
  return res.data
}

export async function getRecentSelections(limit: number | null = null): Promise<SelectionHistoryEntry[]> {
  return commands.getRecentSelections(limit)
}

export async function addRecentSelection(entry: SelectionHistoryEntry, maxCount: number | null = null): Promise<void> {
  const res = await commands.addRecentSelection(entry, maxCount)
  if (res.status === 'error') throwIpcError(res.error)
}

export const removeRecentSelection = unwrapVoidIpc(() => commands.removeRecentSelection)

export const clearRecentSelections = unwrapVoidIpc(() => commands.clearRecentSelections)

export const applyRecentSelectionsMaxCount = unwrapVoidIpc(() => commands.applyRecentSelectionsMaxCount)
