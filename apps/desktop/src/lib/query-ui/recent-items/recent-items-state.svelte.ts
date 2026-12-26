// Factory for the recent-items reactive store. Both the footer (6 most recent) and the
// popover (fuzzy over the full set) read from the same in-memory list.
//
// Two consumers (Search + Selection) each construct their own instance with their own set
// of IPC functions, so one dialog's history can't leak into the other.

import { getAppLogger } from '#lib/logging/logger.js'

/**
 * What a consumer must provide to construct a recent-items store: its IPC and its log category. The shapes mirror
 * Search's existing tauri-commands (`getRecentSearches`, `addRecentSearch`, …) so Search's
 * wrapper can pass them through unchanged.
 */
export interface RecentItemsIPC<E> {
  /** The owning dialog's log category, so a failure names whose recents broke. */
  logCategory: string
  getRecent: () => Promise<E[]>
}

/**
 * The reactive store returned by `createRecentItemsState`. Getters surface state for `$derived`
 * consumers; mutators are the hand-off path for remove/clear flows so the local list stays in
 * sync without round-tripping through `getRecent`.
 */
export interface RecentItemsStore<E> {
  /** Returns the in-memory list, newest first. */
  getList: () => E[]
  /** Test-only reset hook so tests start from a clean slate. */
  resetForTests: () => void
  /** Replace the in-memory list, e.g. after a remove/clear hand-off from the IPC. */
  setList: (next: E[]) => void
  /**
   * Reads the persisted entries from the backend, each time it's called: entries are added behind
   * this list. The last list stays up until the answer is there.
   */
  load: () => Promise<void>
}

/**
 * Constructs a recent-items store bound to a specific set of IPC functions. Search wires the
 * `getRecentSearches`-family; Selection wires the `getRecentSelections`-family.
 */
export function createRecentItemsState<E>(ipc: RecentItemsIPC<E>): RecentItemsStore<E> {
  const log = getAppLogger(ipc.logCategory)
  let entries = $state<E[]>([])
  /** Counts reads and writes of the list, so a read that something newer overtook is dropped. */
  let latest = 0

  return {
    getList: () => entries,
    resetForTests: () => {
      latest++
      entries = []
    },
    setList: (next) => {
      latest++
      entries = next
    },
    load: async () => {
      const read = ++latest
      try {
        const answer = await ipc.getRecent()
        if (read === latest) entries = answer
      } catch (error) {
        log.warn('Failed to load recent items: {error}', { error })
      }
    },
  }
}
