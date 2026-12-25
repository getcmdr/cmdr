/**
 * Pins the pane's loading grace period: a navigation that settles inside 100 ms
 * keeps the previous directory visible, while a genuinely slow one earns the
 * loading screen.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { flushSync } from 'svelte'

import { createListingPresentation, LISTING_LOADING_DELAY_MS } from './listing-presentation.svelte'
import type { SortColumn } from '../../types'

describe('createListingPresentation', () => {
  let dispose: (() => void) | undefined

  interface State {
    listingId: string
    totalCount: number
    loading: boolean
    unlistedCount?: number
    parentRow?: { hasParent: boolean; parentPath: string }
    effectiveSortBy?: SortColumn | null
    /** The pane's volume. */
    volumeId?: string
    /** The volume `listingId` was listed on. */
    listingVolumeId?: string
  }

  function create(initial: State) {
    let listingId = $state(initial.listingId)
    let totalCount = $state(initial.totalCount)
    let loading = $state(initial.loading)
    let unlistedCount = $state(initial.unlistedCount ?? 0)
    let parentRow = $state(initial.parentRow ?? { hasParent: false, parentPath: '' })
    let effectiveSortBy = $state(initial.effectiveSortBy ?? null)
    let volumeId = $state(initial.volumeId ?? 'root')
    let listingVolumeId = $state(initial.listingVolumeId ?? initial.volumeId ?? 'root')
    let presentation!: ReturnType<typeof createListingPresentation>

    dispose = $effect.root(() => {
      presentation = createListingPresentation({
        getListingId: () => listingId,
        getTotalCount: () => totalCount,
        getHiddenCount: () => 0,
        getUnlistedCount: () => unlistedCount,
        getLoading: () => loading,
        getParentRow: () => parentRow,
        getEffectiveSortBy: () => effectiveSortBy,
        getVolumeId: () => volumeId,
        getListingVolumeId: () => listingVolumeId,
      })
    })
    flushSync()

    return {
      presentation,
      set: (next: Partial<State>) => {
        if (next.parentRow !== undefined) parentRow = next.parentRow
        if (next.effectiveSortBy !== undefined) effectiveSortBy = next.effectiveSortBy
        if (next.volumeId !== undefined) volumeId = next.volumeId
        if (next.listingVolumeId !== undefined) listingVolumeId = next.listingVolumeId
        if (next.listingId !== undefined) listingId = next.listingId
        if (next.totalCount !== undefined) totalCount = next.totalCount
        if (next.unlistedCount !== undefined) unlistedCount = next.unlistedCount
        if (next.loading !== undefined) loading = next.loading
        flushSync()
      },
    }
  }

  beforeEach(() => {
    vi.useFakeTimers()
  })

  afterEach(() => {
    dispose?.()
    dispose = undefined
    vi.useRealTimers()
  })

  it('shows loading immediately when the pane has no settled listing yet', () => {
    const { presentation } = create({ listingId: '', totalCount: 0, loading: true })

    expect(presentation.showLoading).toBe(true)
    expect(presentation.loadingShownAfterMs, 'its face waits out the whole reveal').toBe(0)
  })

  it('says the loading screen came up a grace period into the load, so its face still shows at the reveal', () => {
    const { presentation, set } = create({ listingId: 'old', totalCount: 12, loading: false })

    set({ listingId: 'new', totalCount: 0, loading: true })
    vi.advanceTimersByTime(LISTING_LOADING_DELAY_MS)
    flushSync()

    expect(presentation.showLoading).toBe(true)
    expect(presentation.loadingShownAfterMs).toBe(LISTING_LOADING_DELAY_MS)
  })

  it('keeps the settled listing visible when the next load finishes inside the grace period', () => {
    const { presentation, set } = create({ listingId: 'old', totalCount: 12, loading: false })

    set({ listingId: 'new', totalCount: 0, loading: true })
    expect(presentation.showLoading).toBe(false)
    expect(presentation.listingId).toBe('old')
    expect(presentation.totalCount).toBe(12)

    vi.advanceTimersByTime(LISTING_LOADING_DELAY_MS - 1)
    set({ totalCount: 7, loading: false })

    expect(presentation.showLoading).toBe(false)
    expect(presentation.listingId).toBe('new')
    expect(presentation.totalCount).toBe(7)
  })

  // The `..` row belongs to the listing it heads. A jump from `/b` to `/b/test/sub`
  // once kept `/b`'s rows but showed the new `..` (`/b/test`), which `/b` also lists.
  it('keeps the settled listing’s ".." row until the next listing lands', () => {
    const settled = { hasParent: false, parentPath: '' }
    const next = { hasParent: true, parentPath: '/b/test' }
    const { presentation, set } = create({ listingId: 'old', totalCount: 2, loading: false, parentRow: settled })

    set({ listingId: 'new', totalCount: 0, loading: true, parentRow: next })
    expect(presentation.parentRow).toEqual(settled)

    set({ totalCount: 4, loading: false })
    expect(presentation.parentRow).toEqual(next)
  })

  // `listing-complete` sets the new folder's effective column before its cursor lookup
  // awaits, while the settled rows are still the ones on screen: those rows keep theirs.
  it('keeps the settled listing’s effective sort until the next listing lands', () => {
    const { presentation, set } = create({
      listingId: 'old',
      totalCount: 2,
      loading: false,
      effectiveSortBy: 'modified',
    })

    set({ listingId: 'new', loading: true })
    set({ totalCount: 4, effectiveSortBy: 'added' })
    expect(presentation.effectiveSortBy).toBe('modified')

    set({ loading: false })
    expect(presentation.effectiveSortBy).toBe('added')
  })

  it('follows a re-sort while nothing is loading', () => {
    const { presentation, set } = create({
      listingId: 'old',
      totalCount: 2,
      loading: false,
      effectiveSortBy: 'modified',
    })

    set({ effectiveSortBy: 'added' })
    expect(presentation.effectiveSortBy).toBe('added')
  })

  // Every folder of an archive says it, so a load between two of them must not drop the line and
  // jump the rows up and back.
  it('keeps the count of files an archive can’t show through a load', () => {
    const { presentation, set } = create({ listingId: 'old', totalCount: 9, unlistedCount: 2, loading: false })

    set({ listingId: 'new', totalCount: 0, unlistedCount: 0, loading: true })
    expect(presentation.unlistedCount).toBe(2)

    set({ totalCount: 3, unlistedCount: 0, loading: false })
    expect(presentation.unlistedCount).toBe(0)
  })

  // Regression: a Servers pick that started no load kept a share's rows under the
  // Servers columns. Rows from another volume are never the pane's, whatever the path does.
  it('never paints a listing from a volume the pane has left', () => {
    const { presentation, set } = create({ listingId: 'share', totalCount: 9, loading: false, volumeId: 'smb-nas' })

    set({ volumeId: 'network' })

    expect(presentation.listingId).toBe('')
    expect(presentation.totalCount).toBe(0)
    expect(presentation.parentRow.hasParent).toBe(false)
  })

  it('shows the loading screen at once, not the old rows, while a switch to another volume loads', () => {
    const { presentation, set } = create({ listingId: 'share', totalCount: 9, loading: false, volumeId: 'smb-nas' })

    set({ volumeId: 'network', listingId: 'servers', listingVolumeId: 'network', loading: true })

    expect(presentation.listingId).toBe('')
    expect(presentation.totalCount).toBe(0)
    expect(presentation.showLoading).toBe(true)
    expect(presentation.loadingShownAfterMs).toBe(0)

    set({ totalCount: 3, loading: false })
    expect(presentation.listingId).toBe('servers')
    expect(presentation.totalCount).toBe(3)
  })

  it('reveals loading after 100 ms and cancels the timer when the load settles', () => {
    const { presentation, set } = create({ listingId: 'old', totalCount: 12, loading: false })

    set({ listingId: 'new', totalCount: 0, loading: true })
    vi.advanceTimersByTime(LISTING_LOADING_DELAY_MS)
    flushSync()
    expect(presentation.showLoading).toBe(true)

    set({ totalCount: 7, loading: false })
    expect(presentation.showLoading).toBe(false)
  })
})
