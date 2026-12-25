/**
 * The Finder tags on a pane's rows, for the tag filter: which ones there are and on how many rows
 * (`getListingTags`), read while the pane filters by tag or its popover is open. One instance per
 * pane, inside `FilePane`.
 *
 * The backend answers once every row's tags are read, which takes a while in a big folder nobody
 * showed tags in. A typed tag waits for that under the pane's "Reading tags…" cover
 * (`ready`, over the pane's second `createSortHold`); the popover and the badge say it in place
 * (`known` is `null` meanwhile).
 */

import type { ListingTag } from '#lib/ipc/bindings.js'
import { getAppLogger } from '#lib/logging/logger.js'
import { getListingTags, setListingWants } from '#lib/tauri-commands/index.js'
import type { SortHold } from '../sorting/sort-hold.svelte'

const log = getAppLogger('fileExplorer')

export interface ListingTagsDeps {
  getListingId: () => string
  getIncludeHidden: () => boolean
  /** The "Reading tags…" cover while a typed tag waits. */
  hold: Pick<SortHold, 'begin' | 'end' | 'release'>
}

export interface ListingTags {
  /** The tags on the pane's rows, whatever the filter hides; `null` until every row is read. */
  readonly known: ListingTag[] | null
  /** Reads them, joining a read that's already running. */
  load: () => Promise<void>
  /** Reads them again if they were read before: a row came, went, or changed its tags. */
  refresh: () => void
  /**
   * Resolves `true` once the tags are read, or the read gave up, so the filter can go out. Until
   * then the cover is up; its Esc runs `onCancel` and resolves this to `false`.
   */
  ready: (onCancel: () => void) => Promise<boolean>
  /** Forgets them: the pane is on another listing, or nothing here needs them now. */
  reset: () => void
}

export function createListingTags(deps: ListingTagsDeps): ListingTags {
  let known = $state.raw<ListingTag[] | null>(null)
  let reading: Promise<void> | null = null
  /** Counts the rows' changes: one that lands while a read is out makes its answer old. */
  let rowChanges = 0
  /** Bumped by `reset`: an older read's answer is another listing's. */
  let generation = 0
  /** Ends the wait `ready` is in, when Esc or a reset does. */
  let endWait: (() => void) | null = null

  async function read(): Promise<void> {
    const mine = generation
    const listingId = deps.getListingId()
    if (listingId === '') return
    try {
      let readAt: number
      do {
        readAt = rowChanges
        // The backend reads tags only for a pane that wants them, and `FilePane` says so from an
        // effect, which can run after this: say it here first.
        await setListingWants(listingId, { tags: true })
        const tags = await getListingTags(listingId, deps.getIncludeHidden())
        if (mine !== generation) return
        known = tags
      } while (readAt !== rowChanges)
    } catch (error) {
      // Typed refusals: the listing is gone (a navigation), or the read was called off.
      log.debug("Reading a listing's tags ended early: {reason}", {
        reason: (error as { type?: string }).type ?? error,
      })
    }
  }

  function load(): Promise<void> {
    if (reading) return reading
    const mine: Promise<void> = read().finally(() => {
      if (reading === mine) reading = null
    })
    reading = mine
    return mine
  }

  return {
    get known() {
      return known
    },
    load,
    refresh: () => {
      if (known === null) return
      rowChanges++
      void load()
    },
    ready: async (onCancel) => {
      if (known !== null) return true
      let isCancelled = false
      const cancelled = new Promise<void>((resolve) => {
        endWait = () => {
          isCancelled = true
          resolve()
        }
      })
      const token = deps.hold.begin(deps.getListingId(), () => {
        endWait?.()
        onCancel()
      })
      await Promise.race([load(), cancelled])
      deps.hold.end(token)
      endWait = null
      return !isCancelled
    },
    reset: () => {
      generation++
      known = null
      reading = null
      endWait?.()
    },
  }
}
