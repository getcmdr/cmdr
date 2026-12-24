/**
 * Filtering one pane by Finder tags, around its quick filter: whether the pane can, the tags on its
 * rows, the wait for them, what the badge says, and what "Filter by tag…" lists and picks. One
 * instance per pane, inside `FilePane`.
 *
 * It keeps no picks: those are the quick filter's pattern (`quick-filter-controller.svelte.ts`),
 * which the popover rewrites and typing edits.
 */

import { untrack } from 'svelte'
import type { ListingProgressEvent, ListingTag } from '#lib/ipc/bindings.js'
import { hasCapability } from '#lib/platform/index.js'
import { clearPicks, pickedKeys, tagFilterRows, togglePick, type TagFilterRow } from '../../tags/tag-filter-model'
import { tagKey } from '../../tags/tag-key'
import { createSortHold, type SortHold } from '../sorting/sort-hold.svelte'
import { rowCanHoldTags } from '../volume/row-capabilities'
import { filterBadge, filterHintText, type FilterBadge } from './filter-badge-model'
import { createListingTags } from './listing-tags.svelte'
import type { QuickFilterController } from './quick-filter-controller.svelte'
import type { QuickFilterSession } from './quick-filter-session.svelte'
import { parseFilter } from './tag-filter-grammar'

export interface PaneTagFilterDeps {
  getListingId: () => string
  getVolumeId: () => string
  getCurrentPath: () => string
  getIncludeHidden: () => boolean
  /** Moves whenever the pane's rows do: a tag there may have come or gone. */
  getRowsVersion: () => unknown
  subscribeProgress: (listener: (event: ListingProgressEvent) => void) => Promise<() => void>
  filter: Pick<
    QuickFilterController,
    'pattern' | 'pick' | 'filteringTagKeys' | 'isSettled' | 'usedFallback' | 'canFilter'
  >
  getSessionKind: () => QuickFilterSession['kind']
}

export interface PaneTagFilter {
  /** The "Reading tags…" cover while a typed tag waits; `cancel` clears the filter. */
  readonly hold: SortHold
  /** Whether the pane's rows can hold Finder tags, so `tag:` means something here. */
  canFilterByTag: () => boolean
  /** Whether the pane needs its rows' tags for this: `tag:` is in the filter, or the popover is open. */
  readonly wantsTags: boolean
  /** Resolves once the tags are read; `false` when Esc ended the wait (`onCancel` ran). */
  ready: (onCancel: () => void) => Promise<boolean>
  readonly badge: FilterBadge
  /** The badge's hint as a sentence, for the pane's live region. */
  readonly spokenHint: string | null
  /** A tag filters the rows now. */
  readonly isFilteringByTag: boolean

  /** "Filter by tag…" is open on this pane. */
  readonly isPopoverOpen: boolean
  setPopoverOpen: (open: boolean) => void
  /** Whether the popover opened on `listingId` still belongs here. */
  isOpenOn: (listingId: string) => boolean
  /** Every tag is read, and no file here has one. */
  readonly hasNoTagsHere: boolean
  /** The popover's rows; `null` until every tag is read. */
  readonly rows: TagFilterRow[] | null
  toggle: (row: TagFilterRow) => void
  clearPicks: () => void
  dispose: () => void
}

/** Call during component init (it installs effects). */
export function createPaneTagFilter(deps: PaneTagFilterDeps): PaneTagFilter {
  const hold = createSortHold({ subscribe: deps.subscribeProgress })
  const tags = createListingTags({
    getListingId: deps.getListingId,
    getIncludeHidden: deps.getIncludeHidden,
    hold,
  })
  let isPopoverOpen = $state<boolean>(false)
  let isDisposed = $state<boolean>(false)
  /** Every tag seen on this listing, for a picked one whose last file lost it. */
  let seen = $state.raw<ListingTag[]>([])

  function canFilterByTag(): boolean {
    return (
      hasCapability('colorTags') && deps.filter.canFilter() && rowCanHoldTags(deps.getVolumeId(), deps.getCurrentPath())
    )
  }

  const wantsTags = $derived(canFilterByTag() && (isPopoverOpen || parseFilter(deps.filter.pattern).hasTagWord))
  const badge = $derived(
    filterBadge({
      pattern: deps.filter.pattern,
      hasTags: canFilterByTag(),
      known: tags.known,
      filteringTagKeys: deps.filter.filteringTagKeys,
      usedFallback: deps.filter.usedFallback,
      hasCaret: deps.getSessionKind() === 'filter',
      isPopoverOpen,
    }),
  )
  /** What filters now, or what the pattern asks for while that's on its way: a second pick mustn't wait for the first. */
  const pickedTagKeys = $derived(deps.filter.isSettled ? deps.filter.filteringTagKeys : pickedKeys(deps.filter.pattern))
  const rows = $derived(tags.known && tagFilterRows(tags.known, seen, pickedTagKeys))

  function forget(): void {
    tags.reset()
    seen = []
  }

  // A new listing starts over, even with the popover still open over it for a moment.
  $effect(() => {
    void deps.getListingId()
    untrack(forget)
  })

  $effect(() => {
    void deps.getListingId()
    const isWanted = wantsTags
    untrack(() => {
      if (isWanted) void tags.load()
      else forget()
    })
  })

  $effect(() => {
    void deps.getRowsVersion()
    untrack(tags.refresh)
  })

  $effect(() => {
    const now = tags.known
    if (now === null) return
    untrack(() => {
      const here = now.map((tag) => tagKey(tag.name))
      seen = [...now, ...seen.filter((tag) => !here.includes(tagKey(tag.name)))]
    })
  })

  // A typed tag no file had filters nothing, and the badge says so. Once a file here gets it, the
  // badge stops saying it, so the rows have to follow.
  $effect(() => {
    const now = tags.known
    if (now === null) return
    untrack(() => {
      if (!deps.filter.isSettled) return
      const here = now.map((tag) => tagKey(tag.name))
      const isIdle = (key: string) => here.includes(key) && !deps.filter.filteringTagKeys.includes(key)
      if (pickedKeys(deps.filter.pattern).some(isIdle)) deps.filter.pick(deps.filter.pattern)
    })
  })

  return {
    hold,
    canFilterByTag,
    get wantsTags() {
      return wantsTags
    },
    ready: tags.ready,
    get badge() {
      return badge
    },
    get spokenHint() {
      return filterHintText(badge.hint)
    },
    get isFilteringByTag() {
      return deps.filter.filteringTagKeys.length > 0
    },
    get isPopoverOpen() {
      return isPopoverOpen
    },
    setPopoverOpen: (open) => {
      isPopoverOpen = open
    },
    isOpenOn: (listingId) => !isDisposed && deps.getListingId() === listingId && canFilterByTag(),
    get hasNoTagsHere() {
      return rows?.length === 0
    },
    get rows() {
      return rows
    },
    toggle: (row) => {
      if (rows) deps.filter.pick(togglePick(deps.filter.pattern, rows, row))
    },
    clearPicks: () => {
      deps.filter.pick(clearPicks(deps.filter.pattern))
    },
    dispose: () => {
      isDisposed = true
      hold.release()
      tags.reset()
    },
  }
}
