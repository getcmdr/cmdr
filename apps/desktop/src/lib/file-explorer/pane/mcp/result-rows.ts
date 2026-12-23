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

type ResultsPane = Pick<FilePaneAPI, 'getCurrentPath'>

/** Every result each of `names` has, over ALL of them, not only the rows on screen. `null` on a pane that shows a listing. */
function resultsNamed(paneRef: ResultsPane, names: string[]): Map<string, { row: number; path: string }[]> | null {
  const snapshotId = snapshotIdFromPanePath(paneRef.getCurrentPath())
  if (snapshotId === null) return null
  const byName = new Map<string, { row: number; path: string }[]>(names.map((name) => [name, []]))
  for (const [row, { name, path }] of (getSnapshot(snapshotId)?.entries ?? []).entries())
    byName.get(name)?.push({ row, path })
  return byName
}

/** Where `names` sit among the pane's search results, or `null` on a pane that shows a listing. */
export function findResultRows(paneRef: ResultsPane, names: string[]): ResultRows | null {
  const byName = resultsNamed(paneRef, names)
  if (byName === null) return null
  const found: ResultRows = { rows: [], missing: [], shared: [] }
  for (const [name, results] of byName) {
    if (results.length === 0) found.missing.push(name)
    else if (results.length > 1) found.shared.push(name)
    else found.rows.push(results[0].row)
  }
  return found
}

/** The files one name fits: how many, and their paths, up to `MAX_NAMED_PATHS`. */
export interface NamedResult {
  total: number
  paths: string[]
}

/** Thousands of results can share a name (`index.js`), and a refusal listing them all would flood an agent. */
const MAX_NAMED_PATHS = 20

/** The files each of `names` fits, in the order asked, for a tool that acts on paths. `null` on a pane that shows a listing. */
export function findResultPaths(paneRef: ResultsPane, names: string[]): NamedResult[] | null {
  const byName = resultsNamed(paneRef, names)
  if (byName === null) return null
  return names.map((name) => {
    const paths = [...new Set(byName.get(name)?.map((result) => result.path))]
    return { total: paths.length, paths: paths.slice(0, MAX_NAMED_PATHS) }
  })
}

/** What a tool answers for names several results share. */
export function refuseSharedNames(names: string[]): void {
  if (names.length === 0) return
  throw new TypedRefusal(
    'ambiguousName',
    `Several search results share a name: ${names.join(', ')}. Read cmdr://state for their paths, and pick a row by its index and rowRevision.`,
  )
}
