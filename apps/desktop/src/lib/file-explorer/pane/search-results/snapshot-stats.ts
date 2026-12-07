/**
 * The footer figures for a search-results pane, folded out of the in-memory
 * snapshot.
 *
 * A normal pane asks the backend for `ListingStats`, but a snapshot pane has no
 * backend listing to ask about: its rows are a frontend-only array
 * (`lib/search/snapshot-store.svelte.ts`). The fold below produces the same
 * shape from those rows, so `SelectionInfo`, the context-menu header, and every
 * other `stats` reader work on a snapshot pane exactly as they do in a folder.
 *
 * It runs on up to `SNAPSHOT_ENTRIES_CAP` (10,000) rows per selection change,
 * which measures in the tens of microseconds — nothing worth caching.
 *
 * It only adds up each row's `shownSize`, which the backend decides
 * (`SearchResultEntry::shown_sizes`): a hit carries no on-disk size, so its
 * on-disk and "smart" sizes are its content size, and a folder hit (no
 * recursive size) shows none and adds 0 bytes, as its row shows.
 */

import type { SearchResultEntry } from '#lib/ipc/bindings.js'
import type { ListingStats } from '../../types'

interface Fold {
  files: number
  dirs: number
  logical: number
  physical: number
  smart: number
}

function fold(entries: Iterable<SearchResultEntry | undefined>): Fold {
  const out: Fold = { files: 0, dirs: 0, logical: 0, physical: 0, smart: 0 }
  for (const entry of entries) {
    if (!entry) continue
    if (entry.isDirectory) out.dirs += 1
    else out.files += 1
    out.logical += entry.shownSize.logical ?? 0
    out.physical += entry.shownSize.physical ?? 0
    out.smart += entry.shownSize.smart ?? 0
  }
  return out
}

/**
 * Folds `entries` (and the rows `selectedIndices` names) into the stats shape the
 * pane footer reads. An index past the end is ignored: a delete-sync can shrink the
 * snapshot a frame before the selection catches up.
 *
 * The `selected*` fields are `null` for an empty selection, matching what the
 * backend returns when a stats call names no indices.
 */
export function computeSnapshotStats(
  entries: readonly SearchResultEntry[],
  selectedIndices: readonly number[],
): ListingStats {
  const total = fold(entries)
  const selected = selectedIndices.length === 0 ? null : fold(selectedIndices.map((index) => entries[index]))
  return {
    totalFiles: total.files,
    totalDirs: total.dirs,
    totalSize: total.logical,
    totalPhysicalSize: total.physical,
    totalSmartSize: total.smart,
    selectedFiles: selected?.files ?? null,
    selectedDirs: selected?.dirs ?? null,
    selectedSize: selected?.logical ?? null,
    selectedPhysicalSize: selected?.physical ?? null,
    selectedSmartSize: selected?.smart ?? null,
  }
}
