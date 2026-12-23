/**
 * The selected rows as entries, in the order the pane shows them: what Enter on a selection
 * opens. A listing's rows come through the revision-checked read every selection goes through
 * (`../listing/pressed-rows.ts`), a search-results pane's from its view.
 */

import { getSelectionEntries } from '#lib/tauri-commands/index.js'
import type { FileEntry } from '../../types'
import { readPressedRows, type PressedPane } from '../listing/pressed-rows'

export interface SelectedEntriesWant {
  /** At most this many, from the top of the pane. */
  limit: number
  /** Says nothing when the rows don't settle: a read nobody pressed a key for. */
  quiet: boolean
}

export interface SelectedEntriesPane extends PressedPane {
  getIncludeHidden: () => boolean
  /** A search-results pane's rows as its view opens them, `null` on every other pane. */
  getSearchResults: () => FileEntry[] | null
}

/** `null` when the rows never settled (said on screen unless `quiet`) or nothing is selected. */
export async function readSelectedEntries(
  pane: SelectedEntriesPane,
  want: SelectedEntriesWant,
): Promise<FileEntry[] | null> {
  const results = pane.getSearchResults()
  if (results !== null) {
    // `slice`, not an index: a result deleted this moment leaves its row number behind.
    const entries = topRows(pane.getSelectedIndices(), want.limit).flatMap((row) => results.slice(row, row + 1))
    return entries.length > 0 ? entries : null
  }
  const answer = await readPressedRows(
    pane,
    ({ listingId, backendRows, expectedSequence }) =>
      getSelectionEntries(listingId, pane.getIncludeHidden(), topRows(backendRows, want.limit), expectedSequence),
    { cursorFallback: false, announce: !want.quiet },
  )
  return answer.kind === 'read' ? answer.value : null
}

/** The selection keeps the order rows were picked in, so sort it into the pane's. */
function topRows(rows: readonly number[], limit: number): number[] {
  return [...rows].sort((a, b) => a - b).slice(0, limit)
}
