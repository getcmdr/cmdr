/**
 * The Activity window's list: it subscribes before its first read, re-reads on
 * `activity-changed` without dropping the older pages the user loaded, starts over on a filter
 * change, and never lets a late answer overwrite a newer one.
 */

import { describe, it, expect, vi, beforeEach } from 'vitest'
import type { ActivityCursor, ActivityFilter, ActivityPage } from '#lib/ipc/bindings.js'
import { FILE_CHANGE, MEMORY, PROPOSAL, READ, entry } from './activity-test-fixtures'

type PageCall = [ActivityCursor | null, number, ActivityFilter]

const { getActivityPage, listeners } = vi.hoisted(() => ({
  getActivityPage: vi.fn<(...args: PageCall) => Promise<ActivityPage>>(),
  listeners: [] as (() => void)[],
}))

vi.mock('#lib/tauri-commands/index.js', () => ({
  getActivityPage,
  onActivityChanged: vi.fn((handler: () => void) => {
    listeners.push(handler)
    return Promise.resolve(() => {})
  }),
}))

import { ACTIVITY_PAGE, createActivityFeed } from './activity-feed.svelte'

const first = [entry(1, PROPOSAL), entry(2, READ)]
const older = [entry(3, MEMORY)]

beforeEach(() => {
  vi.clearAllMocks()
  vi.useRealTimers()
  listeners.length = 0
})

describe('createActivityFeed', () => {
  it('subscribes, then reads the newest page with the filter it holds', async () => {
    getActivityPage.mockResolvedValueOnce({ entries: first, next: first[1].key, unavailable: [] })
    const feed = createActivityFeed()
    await feed.start()

    expect(listeners).toHaveLength(1)
    expect(getActivityPage).toHaveBeenCalledWith(null, ACTIVITY_PAGE, { kinds: [], sources: [] })
    expect(feed.entries).toEqual(first)
    expect(feed.hasMore).toBe(true)
    expect(feed.loading).toBe(false)
  })

  it('appends an older page from the cursor, then re-reads as many as it shows on a change', async () => {
    vi.useFakeTimers()
    getActivityPage
      .mockResolvedValueOnce({ entries: first, next: first[1].key, unavailable: [] })
      .mockResolvedValueOnce({ entries: older, next: null, unavailable: [] })
    const feed = createActivityFeed()
    await feed.start()
    await feed.loadOlder()

    expect(getActivityPage).toHaveBeenLastCalledWith(first[1].key, ACTIVITY_PAGE, { kinds: [], sources: [] })
    expect(feed.entries).toEqual([...first, ...older])
    expect(feed.hasMore).toBe(false)

    const fresh = [entry(0, FILE_CHANGE), ...first, ...older]
    getActivityPage.mockResolvedValueOnce({ entries: fresh, next: null, unavailable: [] })
    listeners[0]()
    listeners[0]()
    await vi.runAllTimersAsync()

    // One re-read for the burst, from the newest, at least a page and never fewer than it showed.
    expect(getActivityPage).toHaveBeenCalledTimes(3)
    expect(getActivityPage).toHaveBeenLastCalledWith(null, ACTIVITY_PAGE, { kinds: [], sources: [] })
    expect(feed.entries).toEqual(fresh)
  })

  it('starts over at one page when a chip flips', async () => {
    getActivityPage.mockResolvedValue({ entries: first, next: null, unavailable: [] })
    const feed = createActivityFeed()
    await feed.start()

    feed.toggleKind('reads')
    await vi.waitFor(() => {
      expect(getActivityPage).toHaveBeenLastCalledWith(null, ACTIVITY_PAGE, { kinds: ['reads'], sources: [] })
    })
    expect(feed.filtered).toBe(true)

    feed.clearFilters()
    expect(feed.filtered).toBe(false)
  })

  it('drops a late answer that a newer read already replaced', async () => {
    let answerSlow: (page: ActivityPage) => void = () => {}
    getActivityPage
      .mockImplementationOnce(
        () =>
          new Promise((resolve) => {
            answerSlow = resolve
          }),
      )
      .mockResolvedValueOnce({ entries: older, next: null, unavailable: [] })
    const feed = createActivityFeed()
    const started = feed.start()
    await vi.waitFor(() => {
      expect(getActivityPage).toHaveBeenCalledTimes(1)
    })
    await feed.refresh()
    answerSlow({ entries: first, next: null, unavailable: [] })
    await started

    expect(feed.entries).toEqual(older)
  })

  it('names the stores a page couldn’t read, and says so when a read is refused outright', async () => {
    getActivityPage
      .mockResolvedValueOnce({ entries: first, next: null, unavailable: ['operations'] })
      .mockRejectedValueOnce(new Error('test refusal'))
    const feed = createActivityFeed()
    await feed.start()
    expect(feed.unavailable).toEqual(['operations'])

    await feed.refresh()
    expect(feed.loadProblem).toBe(true)
    // The rows the last good read returned stay up under the notice.
    expect(feed.entries).toEqual(first)
  })
})
