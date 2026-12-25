/**
 * A folder that changes while a tool looks its files up: the backend's rows, the pane's
 * rows, and the diffs between them, over the real `createPaneRowState`.
 *
 * The backend moves first and the pane hears of it by diff, as in the app. `changeDuring`
 * lines changes up beside a lookup, which is where #2260's wrong file came from. Assert on NAMES (`selectedNames`, `cursorName`), ❌ never on
 * row numbers: a wrong file is only wrong by name.
 */
import { ListingLookupFailure } from '#lib/tauri-commands/listing-gone.js'
import type { DirectoryDiffBatch } from '../../types'
import { createPaneRowState } from './pane-row-state'

export const BUSY_LISTING_ID = 'listing-busy'

export type FolderChange = { insert: string } | { remove: string }

export function createBusyFolder(options: {
  names: string[]
  /** The pane has a `..` row, so its rows sit one past the backend's. */
  hasParent?: boolean
  selected?: string[]
  /** Whether the pane applies each change at once, or only after the next refused check. */
  paneHears?: 'atOnce' | 'afterRefusal'
}) {
  const offset = options.hasParent ? 1 : 0
  const backend = { rows: [...options.names].sort(), sequence: 0 }
  let listingId = BUSY_LISTING_ID
  let paneRows = [...backend.rows]
  let selected = (options.selected ?? []).map((name) => paneRows.indexOf(name) + offset)
  let cursor = 0
  let undelivered: { batch: DirectoryDiffBatch; rows: string[] }[] = []
  let nextChange: () => FolderChange | null = () => null
  let calls = 0

  const nameAt = (row: number): string | undefined => paneRows[row - offset]

  const rowState = createPaneRowState({
    getListingId: () => listingId,
    getLoading: () => false,
    getOperationActive: () => false,
    getIncludeHidden: () => true,
  })
  rowState.reset()
  rowState.initialize()
  rowState.setBatchApplier((batch) => {
    const landed = undelivered.find((entry) => entry.batch.sequence === batch.sequence)
    if (!landed) throw new Error('A batch the folder never sent')
    // The pane carries its selection and cursor through a diff by file, as the diff sync does.
    const selectedNames = selected.map(nameAt)
    const cursorName = nameAt(cursor)
    paneRows = landed.rows
    selected = selectedNames.flatMap((name) =>
      name && paneRows.includes(name) ? [paneRows.indexOf(name) + offset] : [],
    )
    if (cursorName && paneRows.includes(cursorName)) cursor = paneRows.indexOf(cursorName) + offset
    undelivered = undelivered.filter((entry) => entry !== landed)
    return undefined
  })

  function deliver(): void {
    rowState.receive(undelivered.map((entry) => entry.batch))
  }

  function change(what: FolderChange): void {
    const fromSequence = backend.sequence
    backend.rows =
      'insert' in what ? [...backend.rows, what.insert].sort() : backend.rows.filter((name) => name !== what.remove)
    backend.sequence++
    const batch = {
      fromSequence,
      sequence: backend.sequence,
      totalCount: backend.rows.length,
      changes: [{ type: 'insert' in what ? 'add' : 'remove' }],
      effectiveSortBy: null,
    }
    undelivered.push({ batch: batch as unknown as DirectoryDiffBatch, rows: [...backend.rows] })
    if (options.paneHears !== 'afterRefusal') deliver()
  }

  /**
   * Answers a lookup with a change beside it: under a pane that hears at once, right after the
   * answer was read; under one that lags, right before, so the answer is ahead of the pane.
   */
  function answer<T>(asked: string, read: () => T): Promise<T> {
    calls++
    if (asked !== listingId) return Promise.reject(new ListingLookupFailure({ type: 'gone', listingId: asked }))
    const what = nextChange()
    if (what && options.paneHears === 'afterRefusal') change(what)
    const value = read()
    if (what && options.paneHears !== 'afterRefusal') change(what)
    return Promise.resolve(value)
  }

  return {
    rowState,
    /** Any other row read, answered with a change beside it. */
    answer,
    /** The backend's lookups, in the wrappers' shapes. */
    findFileIndices: (asked: string, names: string[]) =>
      answer(asked, () =>
        Object.fromEntries(names.filter((n) => backend.rows.includes(n)).map((n) => [n, backend.rows.indexOf(n)])),
      ),
    findFileIndex: (asked: string, name: string) =>
      answer(asked, () => (backend.rows.includes(name) ? backend.rows.indexOf(name) : null)),
    getSelectionSnapshot: (asked: string, _hidden: boolean, _rows: number[], expectedSequence: number) => {
      if (asked !== listingId) return Promise.reject(new ListingLookupFailure({ type: 'gone', listingId: asked }))
      if (expectedSequence === backend.sequence) return Promise.resolve({ paths: [], fileCount: 0, folderCount: 0 })
      deliver()
      return Promise.reject(new ListingLookupFailure({ type: 'changed', listingId: asked }))
    },
    /** One change per lookup, in order; `'endless'` never lets a lookup finish on still rows. */
    changeDuring(changes: FolderChange[] | 'endless'): void {
      const queue = changes === 'endless' ? null : [...changes]
      let nth = 0
      nextChange = () => (queue ? (queue.shift() ?? null) : { insert: `aa-${String(nth++).padStart(5, '0')}.txt` })
    },
    /** A re-sort that lands after `ms`, bringing back the selection and cursor it was sent. */
    resortFor(ms: number): void {
      const sent = { selected: [...selected], cursor }
      void rowState.changeView({
        request: () =>
          new Promise<{ sequence: number }>((resolve) =>
            setTimeout(() => {
              // As the real one: a re-sort counts up, whatever the new order.
              resolve({ sequence: ++backend.sequence })
            }, ms),
          ),
        install: () => {
          selected = sent.selected
          cursor = sent.cursor
          return undefined
        },
      })
    },
    /** One change, now, with the pane told at once unless it lags. */
    change,
    /** The pane walks to another folder. */
    leave(): void {
      listingId = 'listing-elsewhere'
      rowState.reset()
      rowState.initialize()
    },
    lookups: () => calls,
    backendNames: () => backend.rows,
    paneNames: () => paneRows,
    selectedNames: () => selected.map(nameAt),
    cursorName: () => nameAt(cursor),
    /** The pane's half, for a `FilePaneAPI` stub. */
    pane: {
      getListingId: () => listingId,
      getCurrentPath: () => '/busy',
      hasParentEntry: () => offset === 1,
      getEffectiveTotalCount: () => paneRows.length + offset,
      getCursorRowCount: () => paneRows.length + offset,
      setPendingCursorName: () => {},
      getRowState: () => rowState,
      getSelectedIndices: () => [...selected],
      releaseSelectionFromOperation: () => null,
      selectAll: () => {
        rowState.invalidateWork()
        selected = paneRows.map((_name, row) => row + offset)
        return Promise.resolve(true)
      },
      setSelectedIndices: (rows: number[]) => {
        rowState.invalidateWork()
        selected = [...rows]
      },
      getCursorIndex: () => cursor,
      setCursorIndex: (row: number) => {
        cursor = row
        return Promise.resolve()
      },
    },
  }
}
