/**
 * Keeps a pane's last settled listing on screen during a short navigation.
 * Fast directory loads never replace useful rows with a transient loading frame;
 * a load that lasts 100 ms earns the normal loading screen, whose face then waits
 * for the shared reveal (`#lib/ui/wait-reveal.ts`).
 *
 * ❗ Only rows of the pane's OWN volume paint: a listing from a volume the pane has
 * left (settled or live) shows as no rows, and a load after a volume switch shows the
 * loading screen at once. A Servers pick that started no load once kept a share's rows
 * under the Servers columns (QA 2026-11-26).
 */

import type { SortColumn } from '../../types'

export const LISTING_LOADING_DELAY_MS = 100

export interface ListingPresentationDeps {
  getListingId: () => string
  getTotalCount: () => number
  /** Hidden items an empty listing hides, for the empty state. */
  getHiddenCount: () => number
  /** Files the listing's archive holds and no pane can show, for the line above the list. */
  getUnlistedCount: () => number
  getLoading: () => boolean
  /** The `..` row the CURRENT path asks for, which moves before its listing lands. */
  getParentRow: () => ParentRow
  /** The column the CURRENT listing is ordered by, set at `listing-complete` while loading still runs. */
  getEffectiveSortBy: () => SortColumn | null
  /** The pane's volume, which moves the moment a switch commits. */
  getVolumeId: () => string
  /** The volume `getListingId()`'s listing was listed on. */
  getListingVolumeId: () => string
}

const NO_PARENT: ParentRow = { hasParent: false, parentPath: '' }

/** Whether a list starts with the synthetic `..` row, and where that row points. */
export interface ParentRow {
  hasParent: boolean
  parentPath: string
}

export interface ListingPresentation {
  /** Listing id the list view should render while a load is in flight. */
  readonly listingId: string
  /** Row count paired with `listingId`. */
  readonly totalCount: number
  /** The hidden items an empty `listingId` hides, paired with `totalCount`. */
  readonly hiddenCount: number
  /** The files the archive of `listingId` can't show, kept through a load so the line above the list doesn't blink. */
  readonly unlistedCount: number
  /**
   * The `..` row paired with `listingId`. It is part of that listing: the current
   * path's `..` over the previous rows can repeat one of them (`/a` → `/a/b/c` makes
   * it `/a/b`), a duplicate key in the list's keyed `#each`.
   */
  readonly parentRow: ParentRow
  /**
   * The column the rows of `listingId` are ordered by, which decides the date they show
   * (`displayed-date.ts`). The pane takes the next listing's at `listing-complete`, before
   * its loading ends, so the settled rows keep theirs until then.
   */
  readonly effectiveSortBy: SortColumn | null
  /** Whether the loading screen has outlasted the grace period. */
  readonly showLoading: boolean
  /**
   * How far into the load the loading screen mounted: the grace period, or `0` at startup
   * or after a volume switch (no settled rows to keep). `LoadingIcon` counts it so its face still appears
   * `WAIT_REVEAL_AFTER_MS` after the load began (`#lib/ui/wait-reveal.ts`).
   */
  readonly loadingShownAfterMs: number
}

export function createListingPresentation(deps: ListingPresentationDeps): ListingPresentation {
  let settledListingId = $state('')
  let settledTotalCount = $state(0)
  let settledHiddenCount = $state(0)
  let settledUnlistedCount = $state(0)
  let settledParentRow = $state<ParentRow>(NO_PARENT)
  let settledEffectiveSortBy = $state<SortColumn | null>(null)
  let settledVolumeId = $state('')
  let showLoading = $state(deps.getLoading())
  let loadingShownAfterMs = $state(0)

  /** Whether the settled rows are the pane's to keep showing: there are some, from its own volume. */
  function hasOwnSettledRows(): boolean {
    return settledListingId !== '' && settledVolumeId === deps.getVolumeId()
  }

  /** Whether the list shows rows at all: the settled ones while loading, the live ones after, either only on the pane's volume. */
  function showsRows(): boolean {
    return deps.getLoading() ? hasOwnSettledRows() : deps.getListingVolumeId() === deps.getVolumeId()
  }

  $effect(() => {
    const loading = deps.getLoading()
    let delayTimer: ReturnType<typeof setTimeout> | undefined

    if (!loading) {
      const listingId = deps.getListingId()
      if (listingId) {
        settledListingId = listingId
        settledTotalCount = deps.getTotalCount()
        settledHiddenCount = deps.getHiddenCount()
        settledUnlistedCount = deps.getUnlistedCount()
        settledParentRow = deps.getParentRow()
        settledEffectiveSortBy = deps.getEffectiveSortBy()
        settledVolumeId = deps.getListingVolumeId()
      }
      showLoading = false
    } else if (!hasOwnSettledRows()) {
      // Startup, or a switch to another volume: no useful rows to preserve.
      loadingShownAfterMs = 0
      showLoading = true
    } else {
      showLoading = false
      delayTimer = setTimeout(() => {
        loadingShownAfterMs = LISTING_LOADING_DELAY_MS
        showLoading = true
      }, LISTING_LOADING_DELAY_MS)
    }

    return () => {
      if (delayTimer !== undefined) clearTimeout(delayTimer)
    }
  })

  return {
    get listingId() {
      if (!showsRows()) return ''
      return deps.getLoading() ? settledListingId : deps.getListingId()
    },
    get totalCount() {
      if (!showsRows()) return 0
      return deps.getLoading() ? settledTotalCount : deps.getTotalCount()
    },
    get hiddenCount() {
      if (!showsRows()) return 0
      return deps.getLoading() ? settledHiddenCount : deps.getHiddenCount()
    },
    get unlistedCount() {
      if (!showsRows()) return 0
      return deps.getLoading() ? settledUnlistedCount : deps.getUnlistedCount()
    },
    get parentRow() {
      if (!showsRows()) return NO_PARENT
      return deps.getLoading() ? settledParentRow : deps.getParentRow()
    },
    get effectiveSortBy() {
      return deps.getLoading() ? settledEffectiveSortBy : deps.getEffectiveSortBy()
    },
    get showLoading() {
      return showLoading
    },
    get loadingShownAfterMs() {
      return loadingShownAfterMs
    },
  }
}
