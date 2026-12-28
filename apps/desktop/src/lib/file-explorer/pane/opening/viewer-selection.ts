/**
 * The file F3 opens in the viewer, and the files N and P go through from there. With several
 * files selected it's those alone, in the pane's order, starting at the cursor's file when it's
 * one of them and else at the first, wherever the cursor is. Folders don't count, and one
 * selected file is no trip, so F3 then opens the cursor's file as ever.
 */

import type { FileEntry } from '../../types'
import type { FilePaneAPI } from '../types'
import { readSelectedEntries, type SelectedEntriesPane } from './selected-entries'

export type ViewerSelection =
  /** Fewer than two files selected, or a search-results pane, whose files share no folder to step in. */
  | { kind: 'none' }
  /** The rows never held still, which the read said on screen already. */
  | { kind: 'unsettled' }
  /** Two or more, in the pane's order. */
  | { kind: 'files'; files: FileEntry[] }

export async function readViewerSelection(pane: SelectedEntriesPane): Promise<ViewerSelection> {
  if (pane.getSelectedIndices().length < 2 || pane.getSearchResults() !== null) return { kind: 'none' }
  const entries = await readSelectedEntries(pane, { limit: Number.POSITIVE_INFINITY, quiet: false })
  if (entries === null) return { kind: 'unsettled' }
  const files = entries.filter((entry) => !entry.isDirectory)
  return files.length < 2 ? { kind: 'none' } : { kind: 'files', files }
}

/**
 * What F3 opens in `pane`, `null` for nothing. `among` names the selected files to step through,
 * absent for the whole folder.
 */
export async function pickFileToView(
  pane: Pick<FilePaneAPI, 'readViewerSelection' | 'refreshCursorEntry'>,
): Promise<{ file: FileEntry; among?: string[] } | null> {
  const selection = await pane.readViewerSelection()
  if (selection.kind === 'unsettled') return null
  const atCursor = await pane.refreshCursorEntry()
  if (selection.kind === 'files') {
    const { files } = selection
    const file = files.find(({ name }) => name === atCursor?.name) ?? files[0]
    return { file, among: files.map(({ name }) => name) }
  }
  return !atCursor || atCursor.isDirectory || atCursor.name === '..' ? null : { file: atCursor }
}
