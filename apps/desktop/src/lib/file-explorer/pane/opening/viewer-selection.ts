/**
 * The file F3 opens in the viewer, always the cursor's, and the files N and P go through from
 * there: the selected ones, in the pane's order, when the cursor is on one of them and they're
 * two or more. Otherwise it's the whole folder, as if nothing were selected. Folders don't count
 * as files, and with the cursor on one F3 does nothing.
 */

import type { FileEntry } from '../../types'
import type { FilePaneAPI } from '../types'
import { readSelectedEntries, type SelectedEntriesPane } from './selected-entries'

export type ViewerSelection =
  /**
   * The cursor is off the selection, fewer than two files are selected, or it's a search-results
   * pane, whose files share no folder to step in.
   */
  | { kind: 'none' }
  /** The rows never held still, which the read said on screen already. */
  | { kind: 'unsettled' }
  /** Two or more, in the pane's order. */
  | { kind: 'files'; files: FileEntry[] }

/** ❗ Whether the cursor is on the selection is settled before any row is asked for: a big one takes a while. */
export async function readViewerSelection(pane: SelectedEntriesPane): Promise<ViewerSelection> {
  const selected = pane.getSelectedIndices()
  if (selected.length < 2 || !selected.includes(pane.getCursorIndex())) return { kind: 'none' }
  if (pane.getSearchResults() !== null) return { kind: 'none' }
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
  // Asked together, so both answer for the moment of the press.
  const [selection, file] = await Promise.all([pane.readViewerSelection(), pane.refreshCursorEntry()])
  if (selection.kind === 'unsettled' || !file || file.isDirectory || file.name === '..') return null
  const among = selection.kind === 'files' ? selection.files.map(({ name }) => name) : []
  // The rows can move while they're read, so the names have the last word.
  return among.includes(file.name) ? { file, among } : { file }
}
