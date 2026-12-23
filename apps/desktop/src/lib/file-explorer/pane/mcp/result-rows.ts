/**
 * Names on a search-results pane, for the tools that take them. Its rows live in the snapshot
 * store and no listing stands behind them, so there's no index to look up and nothing to wait for.
 */
import { getSnapshot, snapshotIdFromPanePath } from '#lib/search/snapshot-store.svelte.js'
import { TypedRefusal } from '../file-operations/typed-refusal'
import type { FilePaneAPI } from '../types'

export interface ResultRows {
  /** The row of each name exactly one result has. */
  rows: number[]
  missing: string[]
  /** Names several results share: results come from many folders, so the name alone can't pick one. */
  shared: string[]
}

/** Where `names` sit among the pane's search results, or `null` on a pane that shows a listing. */
export function findResultRows(paneRef: Pick<FilePaneAPI, 'getCurrentPath'>, names: string[]): ResultRows | null {
  const snapshotId = snapshotIdFromPanePath(paneRef.getCurrentPath())
  if (snapshotId === null) return null
  const rowsByName = new Map<string, number[]>(names.map((name) => [name, []]))
  for (const [row, entry] of (getSnapshot(snapshotId)?.entries ?? []).entries()) rowsByName.get(entry.name)?.push(row)
  const found: ResultRows = { rows: [], missing: [], shared: [] }
  for (const [name, rows] of rowsByName) {
    if (rows.length === 0) found.missing.push(name)
    else if (rows.length > 1) found.shared.push(name)
    else found.rows.push(rows[0])
  }
  return found
}

/** What a tool answers for names several results share. */
export function refuseSharedNames(names: string[]): void {
  if (names.length === 0) return
  throw new TypedRefusal(
    'ambiguousName',
    `Several search results share a name: ${names.join(', ')}. Read cmdr://state for their paths, and pick a row by its index.`,
  )
}
