/**
 * Sort orchestration for the two panes: column-click cycling, order toggles, the
 * atomic MCP set, and the re-sort-both-panes hook the directory-sort-mode effect
 * drives. Lifted out of `DualPaneExplorer` so the component keeps only the
 * one-line `export` delegates plus the reactive `$effect` that calls
 * `resortPaneWithCurrentSort` when the sort mode changes (that stays component
 * wiring — a reactive read + init gate, not logic).
 *
 * The pure helpers stay in `sorting-handlers.ts` (`getNewSortOrder`,
 * `collectSortState`); this factory is the IPC-touching
 * orchestration over them, in the `clipboard-operations` / `file-operation-commands`
 * factory shape: pass a `SortOperationsDeps` of live store reads/writes, get back
 * the command bodies.
 */

import { resortListing, showDateSortMenu, type MenuAnchor } from '#lib/tauri-commands/index.js'
import { getDirectorySortMode } from '#lib/settings/reactive-settings.svelte.js'
import { getSnapshot, snapshotIdFromPanePath } from '#lib/search/snapshot-store.svelte.js'
import { nextSnapshotSort, sortSnapshot } from '#lib/search/snapshot-sort.svelte.js'
import type { SortColumn, SortOrder } from '../../types'
import { defaultSortOrders } from '../../types'
import type { FilePaneAPI } from '../types'
import { getNewSortOrder, collectSortState } from './sorting-handlers'
import { commitSizeSortLimit } from '../../git/commit-count-fill'
import { addToastForPane } from '#lib/ui/toast/index.js'
import { tString } from '#lib/intl/messages.svelte.js'
import { formatInteger } from '#lib/intl/number-format.js'
import { sortFallbackMessage } from './sort-fallback'

export interface SortOperationsDeps {
  getPaneRef: (pane: 'left' | 'right') => FilePaneAPI | undefined
  getPaneSort: (pane: 'left' | 'right') => { sortBy: SortColumn; sortOrder: SortOrder }
  setPaneSort: (pane: 'left' | 'right', sortBy: SortColumn, sortOrder: SortOrder) => void
  getShowHiddenFiles: () => boolean
  getFocusedPane: () => 'left' | 'right'
  /**
   * The pane's "Auto set column widths" state where its widths are the user's to set (a file
   * pane's Full view), else `null`: the header popup shows the check only then.
   */
  getAutoColumnWidths?: (pane: 'left' | 'right') => boolean | null
}

export interface SortOperations {
  /** Column-header click: cycles order on the same column, applies the column's
   *  default order on a new column, re-sorts, and commits the new sort to the
   *  store (persistence reacts). Cancels rename + type-to-jump first (a re-sort
   *  invalidates the listing's index space). */
  handleSortChange: (pane: 'left' | 'right', newColumn: SortColumn) => Promise<void>
  /** Re-sorts one pane in place with its current column/order but the current
   *  `directorySortMode`. Driven by the component's sort-mode `$effect`. */
  resortPaneWithCurrentSort: (pane: 'left' | 'right') => Promise<void>
  /** Sets column + order atomically for a pane (MCP `sort`, race-free). */
  setSort: (column: SortColumn, order: 'asc' | 'desc', pane: 'left' | 'right') => Promise<void>
  /** Sets the sort column for a pane (defaults to focused). Palette entry. */
  setSortColumn: (column: SortColumn, pane?: 'left' | 'right') => void
  /** Sets the sort order for a pane (defaults to focused). Palette entry. */
  setSortOrder: (order: 'asc' | 'desc' | 'toggle', pane?: 'left' | 'right') => void
  /** Opens the header's native Sort by popup over `pane`, its requested column checked: at
   *  `anchor` (the chevron), or at the pointer when `null` (a right-click). Resolves when the
   *  menu closes; the pick comes back through `pickSortColumn`. */
  openDateSortMenu: (pane: 'left' | 'right', anchor: MenuAnchor | null) => Promise<void>
  /** A Sort by popup pick: sorts `pane` by `column` at its default order, or does nothing
   *  when that's the column the pane already asked for (the checked item). */
  pickSortColumn: (pane: 'left' | 'right', column: SortColumn) => Promise<void>
}

export function createSortOperations(deps: SortOperationsDeps): SortOperations {
  /**
   * Says why the rows follow Modified when the user picks a sort COLUMN that lands
   * in a fallback. Only then: an order flip of the column already shown, a re-sort
   * they didn't start (a settings flip), or landing in a folder already sorted that
   * way stays quiet, the column header's glyph telling the rest. The toast stack's
   * own live region speaks it, so ❌ no `announce` beside it (it would read twice).
   */
  function sayWhyFallback(
    pane: 'left' | 'right',
    sort: { previous: SortColumn | null; requested: SortColumn; effective: SortColumn },
  ): void {
    if (sort.requested === sort.previous) return
    const message = sortFallbackMessage(sort.requested, sort.effective)
    if (message !== null) addToastForPane(pane, message, { level: 'info' })
  }

  /** Sorts a snapshot pane, saying why when a newly picked column falls back. */
  async function sortSnapshotPane(
    pane: 'left' | 'right',
    snapshotId: string,
    sort: { column: SortColumn; order: SortOrder } | null,
  ): Promise<void> {
    const previous = getSnapshot(snapshotId)?.sort?.column ?? null
    const applied = await sortSnapshot(snapshotId, sort)
    if (applied) sayWhyFallback(pane, { previous, requested: applied.column, effective: applied.effectiveSortBy })
  }

  async function sortPane(pane: 'left' | 'right', column: SortColumn, order: SortOrder, persist: boolean) {
    const ref = deps.getPaneRef(pane)
    if (!ref?.getListingId()) return
    const previous = deps.getPaneSort(pane).sortBy
    await ref.getRowState().changeView({
      isCurrent: () => deps.getPaneRef(pane) === ref,
      request: (token) => {
        const state = collectSortState(ref)
        return resortListing(
          token.listingId,
          column,
          order,
          state.cursorFilename,
          token.includeHidden,
          state.backendSelection,
          getDirectorySortMode(),
          token.sequence,
        )
      },
      install: (result) => {
        // The REQUESTED column persists; the result's effective one only orders the rows.
        if (persist) deps.setPaneSort(pane, column, order)
        const effects = ref.applyRowResult(result)
        if (persist) sayWhyFallback(pane, { previous, requested: column, effective: result.effectiveSortBy })
        return effects
      },
    })
  }
  /**
   * The snapshot id a pane is showing, or `null` for an ordinary pane.
   *
   * A search-results pane sorts its SNAPSHOT, in the store, because every consumer
   * resolves the index the user sees against `snapshot.entries[i]`. Its tab's
   * `sortBy` / `sortOrder` belong to the folder the user came from and must not be
   * touched, so this branch returns before any `setPaneSort` or `resortListing`.
   * Reads the pane's own path rather than a capability, because the id is in it.
   */
  function snapshotPaneId(pane: 'left' | 'right'): string | null {
    const currentPath = deps.getPaneRef(pane)?.getCurrentPath()
    return currentPath === undefined ? null : snapshotIdFromPanePath(currentPath)
  }

  /**
   * Whether `column` is Size on a commit list too long to count in full
   * (`git/commit-count-fill.ts`), in which case it says so and the sort stays as it
   * was: most rows there have no count to sort by.
   */
  function refusesSizeSort(pane: 'left' | 'right', column: SortColumn): boolean {
    if (column !== 'size') return false
    const listingId = deps.getPaneRef(pane)?.getListingId()
    const limit = listingId ? commitSizeSortLimit(listingId) : null
    if (limit === null) return false
    addToastForPane(pane, tString('fileExplorer.git.sizeSortTooManyCommits', { limitText: formatInteger(limit) }), {
      level: 'info',
    })
    return true
  }

  async function handleSortChange(pane: 'left' | 'right', newColumn: SortColumn): Promise<void> {
    // Cancel any active rename on the affected pane (sort invalidates indices)
    deps.getPaneRef(pane)?.cancelRename()
    // Re-sort changes the listing's index space; any in-flight type-to-jump
    // match would land on the wrong row.
    deps.getPaneRef(pane)?.clearJumpState()

    const snapshotId = snapshotPaneId(pane)
    if (snapshotId !== null) {
      // The same tri-state a header click runs, so the keyboard and the mouse
      // can't disagree about where the third press lands.
      await sortSnapshotPane(pane, snapshotId, nextSnapshotSort(getSnapshot(snapshotId)?.sort ?? null, newColumn))
      return
    }

    const paneRef = deps.getPaneRef(pane)
    const listingId = paneRef?.getListingId()
    if (!listingId) return
    if (refusesSizeSort(pane, newColumn)) return

    const { sortBy, sortOrder } = deps.getPaneSort(pane)
    const newOrder = newColumn === sortBy ? getNewSortOrder(newColumn, sortBy, sortOrder) : defaultSortOrders[newColumn]

    await sortPane(pane, newColumn, newOrder, true)
  }

  async function resortPaneWithCurrentSort(pane: 'left' | 'right'): Promise<void> {
    const snapshotId = snapshotPaneId(pane)
    if (snapshotId !== null) {
      // `directorySortMode` crosses to the backend comparator on every snapshot
      // sort too, so a snapshot pane already ordered by a column has to re-ask
      // when the setting flips. One in the ranked order has nothing to redo.
      const sort = getSnapshot(snapshotId)?.sort
      if (sort) await sortSnapshot(snapshotId, sort)
      return
    }

    const paneRef = deps.getPaneRef(pane)
    const listingId = paneRef?.getListingId()
    if (!listingId) return

    const { sortBy, sortOrder } = deps.getPaneSort(pane)
    await sortPane(pane, sortBy, sortOrder, false)
  }

  async function setSort(column: SortColumn, order: 'asc' | 'desc', pane: 'left' | 'right'): Promise<void> {
    const newOrderAsked: SortOrder = order === 'asc' ? 'ascending' : 'descending'
    const snapshotId = snapshotPaneId(pane)
    if (snapshotId !== null) {
      // The atomic set names both halves, so there is no cycle to run and no way
      // to ask for the ranked order through it. An agent restores that by opening
      // the snapshot again.
      await sortSnapshotPane(pane, snapshotId, { column, order: newOrderAsked })
      return
    }

    const paneRef = deps.getPaneRef(pane)
    const listingId = paneRef?.getListingId()
    if (!listingId) return
    if (refusesSizeSort(pane, column)) return

    const newOrder: SortOrder = newOrderAsked
    await sortPane(pane, column, newOrder, true)
  }

  function setSortColumn(column: SortColumn, pane?: 'left' | 'right'): void {
    void handleSortChange(pane ?? deps.getFocusedPane(), column)
  }

  function setSortOrder(order: 'asc' | 'desc' | 'toggle', pane?: 'left' | 'right'): void {
    const targetPane = pane ?? deps.getFocusedPane()
    // On a snapshot pane the live order is the SNAPSHOT's, and a pane in the
    // ranked order has no column to re-point, so there is nothing to flip.
    const snapshotId = snapshotPaneId(targetPane)
    const snapshotSort = snapshotId === null ? null : (getSnapshot(snapshotId)?.sort ?? null)
    if (snapshotId !== null && snapshotSort === null) return
    const { sortOrder: currentOrder, sortBy: currentColumn } = snapshotSort
      ? { sortOrder: snapshotSort.order, sortBy: snapshotSort.column }
      : deps.getPaneSort(targetPane)

    let newOrder: SortOrder
    if (order === 'toggle') {
      newOrder = currentOrder === 'ascending' ? 'descending' : 'ascending'
    } else {
      newOrder = order === 'asc' ? 'ascending' : 'descending'
    }

    if (newOrder === currentOrder) return
    // A snapshot pane takes the order straight: routing it through the cycle
    // would land the third press on the ranked order instead of the flip asked
    // for. An ordinary pane re-applies by pretending to click the same column,
    // which is what triggers the toggle in the handler.
    if (snapshotId !== null) void sortSnapshot(snapshotId, { column: currentColumn, order: newOrder })
    else void handleSortChange(targetPane, currentColumn)
  }

  /** The column `pane` ASKED for: a snapshot pane's own (`null` in its ranked order), else the tab's. */
  function requestedColumn(pane: 'left' | 'right'): SortColumn | null {
    const snapshotId = snapshotPaneId(pane)
    if (snapshotId !== null) return getSnapshot(snapshotId)?.sort?.column ?? null
    return deps.getPaneSort(pane).sortBy
  }

  async function openDateSortMenu(pane: 'left' | 'right', anchor: MenuAnchor | null): Promise<void> {
    await showDateSortMenu(pane, requestedColumn(pane), deps.getAutoColumnWidths?.(pane) ?? null, anchor)
  }

  async function pickSortColumn(pane: 'left' | 'right', column: SortColumn): Promise<void> {
    // The checked item: a click would flip the order, which a menu that shows no order can't promise.
    if (requestedColumn(pane) === column) return
    await handleSortChange(pane, column)
  }

  return {
    handleSortChange,
    resortPaneWithCurrentSort,
    setSort,
    setSortColumn,
    setSortOrder,
    openDateSortMenu,
    pickSortColumn,
  }
}
