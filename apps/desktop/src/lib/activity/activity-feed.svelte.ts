/**
 * The Activity window's list: the pages read so far, the filter chips, and the refetch on
 * `activity-changed`. One instance per window (`createActivityFeed`), owned by the route.
 *
 * Subscribe, don't poll: the backend announces every move in any of the four stores, and the
 * feed re-reads from the newest entry, as many entries as it already shows (up to one max
 * page), so a burst of new rows never shoves away the older ones the user scrolled to.
 */

import type {
  ActivityCursor,
  ActivityEntry,
  ActivityFilter,
  ActivityKindFilter,
  ActivitySourceFilter,
  ActivityStore,
} from '#lib/ipc/bindings.js'
import type { UnlistenFn } from '@tauri-apps/api/event'
import { SvelteSet } from 'svelte/reactivity'
import { getActivityPage, onActivityChanged } from '#lib/tauri-commands/index.js'
import { getAppLogger } from '#lib/logging/logger.js'

const log = getAppLogger('activity')

/** One page. The backend's ceiling is 200 (`page::MAX_PAGE`). */
export const ACTIVITY_PAGE = 50
const MAX_PAGE = 200

/** Bursts (a sweep staging ten proposals) arrive as many events; one re-read covers them all. */
const REFETCH_DEBOUNCE_MS = 150

export interface ActivityFeed {
  readonly entries: ActivityEntry[]
  readonly unavailable: ActivityStore[]
  readonly hasMore: boolean
  /** The first read hasn't answered yet. */
  readonly loading: boolean
  readonly loadingOlder: boolean
  /** The last read was refused outright (not a missing store, which `unavailable` names). */
  readonly loadProblem: boolean
  readonly kinds: ReadonlySet<ActivityKindFilter>
  readonly sources: ReadonlySet<ActivitySourceFilter>
  readonly filtered: boolean
  start(): Promise<void>
  dispose(): void
  refresh(): Promise<void>
  loadOlder(): Promise<void>
  toggleKind(kind: ActivityKindFilter): void
  toggleSource(source: ActivitySourceFilter): void
  clearFilters(): void
}

export function createActivityFeed(): ActivityFeed {
  let entries = $state<ActivityEntry[]>([])
  let unavailable = $state<ActivityStore[]>([])
  let next = $state<ActivityCursor | null>(null)
  let loading = $state(true)
  let loadingOlder = $state(false)
  let loadProblem = $state(false)
  const kinds = new SvelteSet<ActivityKindFilter>()
  const sources = new SvelteSet<ActivitySourceFilter>()

  /** Bumped by every fresh read, so an older answer landing late can't overwrite a newer one. */
  let generation = 0
  let unlisten: UnlistenFn | undefined
  let debounce: ReturnType<typeof setTimeout> | undefined
  let disposed = false

  function filter(): ActivityFilter {
    return { kinds: [...kinds], sources: [...sources] }
  }

  async function refresh(): Promise<void> {
    const mine = ++generation
    const limit = Math.min(MAX_PAGE, Math.max(ACTIVITY_PAGE, entries.length))
    try {
      const page = await getActivityPage(null, limit, filter())
      if (mine !== generation || disposed) return
      entries = page.entries
      unavailable = page.unavailable
      next = page.next
      loadProblem = false
    } catch (error) {
      if (mine !== generation || disposed) return
      log.warn("Couldn't read the activity history: {error}", { error })
      loadProblem = true
    } finally {
      if (mine === generation) {
        loading = false
        loadingOlder = false
      }
    }
  }

  async function loadOlder(): Promise<void> {
    if (next === null || loadingOlder) return
    const mine = generation
    loadingOlder = true
    try {
      const page = await getActivityPage(next, ACTIVITY_PAGE, filter())
      if (mine !== generation || disposed) return
      entries = [...entries, ...page.entries]
      next = page.next
      // A store that dropped out mid-scroll is named too; one that came back isn't un-named
      // until the next fresh read, since the pages above may still lack its entries.
      unavailable = [...unavailable, ...page.unavailable.filter((store) => !unavailable.includes(store))]
    } catch (error) {
      if (mine !== generation || disposed) return
      log.warn("Couldn't read older activity: {error}", { error })
      loadProblem = true
    } finally {
      if (mine === generation) loadingOlder = false
    }
  }

  /** A filter change starts over from the newest entry, at one page. */
  function refilter(): void {
    entries = []
    next = null
    loading = true
    void refresh()
  }

  return {
    get entries() {
      return entries
    },
    get unavailable() {
      return unavailable
    },
    get hasMore() {
      return next !== null
    },
    get loading() {
      return loading
    },
    get loadingOlder() {
      return loadingOlder
    },
    get loadProblem() {
      return loadProblem
    },
    get kinds() {
      return kinds
    },
    get sources() {
      return sources
    },
    get filtered() {
      return kinds.size > 0 || sources.size > 0
    },
    async start() {
      // Subscribed BEFORE the first read: a change landing while it's in flight then re-reads
      // after it, instead of being lost between the two.
      unlisten = await onActivityChanged(() => {
        clearTimeout(debounce)
        debounce = setTimeout(() => void refresh(), REFETCH_DEBOUNCE_MS)
      })
      await refresh()
    },
    dispose() {
      disposed = true
      clearTimeout(debounce)
      unlisten?.()
    },
    refresh,
    loadOlder,
    toggleKind(kind) {
      if (!kinds.delete(kind)) kinds.add(kind)
      refilter()
    },
    toggleSource(source) {
      if (!sources.delete(source)) sources.add(source)
      refilter()
    },
    clearFilters() {
      kinds.clear()
      sources.clear()
      refilter()
    },
  }
}
