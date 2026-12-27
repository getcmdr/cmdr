/**
 * The rows the "Open with" menu (⌃O) opens: the pane's selection, else its cursor row, read once as
 * the menu goes up. A listing's come through the revision-checked read every press goes through
 * (`../listing/pressed-rows.ts`), a search-results pane's from its view.
 */

import { getSelectionSnapshot } from '#lib/tauri-commands/index.js'
import type { FileEntry } from '../../types'
import { readPressedRows } from '../listing/pressed-rows'
import { readSelectedEntries, type SelectedEntriesPane } from './selected-entries'

export interface OpenWithRows {
  paths: string[]
  /** The pane's listing, or `null` over search results, which have none. */
  listingId: string | null
  fileCount: number
  folderCount: number
}

export interface OpenWithPane extends SelectedEntriesPane {
  /** A search-results pane's cursor row. Read on no other pane. */
  getCursorResult: () => FileEntry | undefined
  /** The cursor is on a row that's no file, like an unfinished connection's. */
  isOnOtherRow: () => boolean
}

/** `null` with nothing to open (the `..` row, an empty pane), or when the rows never settled, which is said on screen. */
export async function readOpenWithRows(pane: OpenWithPane): Promise<OpenWithRows | null> {
  if (pane.getSearchResults() !== null) {
    const cursor = pane.getCursorResult()
    const entries =
      (await readSelectedEntries(pane, { limit: Number.POSITIVE_INFINITY, quiet: false })) ?? (cursor ? [cursor] : [])
    if (entries.length === 0) return null
    const folderCount = entries.filter((entry) => entry.isDirectory).length
    return {
      paths: entries.map((entry) => entry.path),
      listingId: null,
      fileCount: entries.length - folderCount,
      folderCount,
    }
  }
  if (pane.getSelectedIndices().length === 0 && pane.isOnOtherRow()) return null
  const answer = await readPressedRows(
    pane,
    async ({ listingId, backendRows, expectedSequence }) => ({
      ...(await getSelectionSnapshot(listingId, pane.getIncludeHidden(), backendRows, expectedSequence)),
      listingId,
    }),
    { cursorFallback: true },
  )
  return answer.kind === 'read' && answer.value.paths.length > 0 ? answer.value : null
}
