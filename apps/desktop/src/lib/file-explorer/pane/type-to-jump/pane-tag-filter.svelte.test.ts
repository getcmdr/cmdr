/**
 * A pane's tag filter over a real quick filter, with only the IPC faked: when it reads the tags,
 * that a pick and a typed tag are one state, and that a new listing starts over.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { flushSync } from 'svelte'

const { ipc } = vi.hoisted(() => ({
  ipc: { setListingNameFilter: vi.fn(), setListingWants: vi.fn(), getListingTags: vi.fn() },
}))
vi.mock('#lib/tauri-commands/index.js', async (importOriginal) => ({
  ...(await importOriginal<typeof import('#lib/tauri-commands/index.js')>()),
  ...ipc,
}))
vi.mock('#lib/stores/volume-store.svelte.js', () => ({ getVolumes: () => [] }))

import type { ListingTag, PaneFilter } from '#lib/ipc/bindings.js'
import { withCapabilities } from '#lib/platform/test-platform.js'
import { tagKey } from '../../tags/tag-key'
import { createListingUpdateQueue } from '../listing/listing-update-queue'
import { createPaneTagFilter } from './pane-tag-filter.svelte'
import { createQuickFilterController } from './quick-filter-controller.svelte'

let here: ListingTag[] = []
const settle = async () => {
  for (let i = 0; i < 4; i++) await new Promise((resolve) => setTimeout(resolve, 0))
  flushSync()
}

function setup() {
  const pane = $state({ listingId: 'listing-1', rows: 0, path: '/Users/test_user_1' })
  let filter!: ReturnType<typeof createQuickFilterController>
  let tagFilter!: ReturnType<typeof createPaneTagFilter>
  const dispose = $effect.root(() => {
    filter = createQuickFilterController({
      runListingUpdate: createListingUpdateQueue(),
      getListingId: () => pane.listingId,
      getLoading: () => false,
      getHasBackendListing: () => true,
      getIncludeHidden: () => false,
      getHasParent: () => false,
      getCursorFilename: () => undefined,
      getSelectedIndices: () => [],
      apply: vi.fn(),
      tags: { canFilterByTag: () => tagFilter.canFilterByTag(), ready: (cancel) => tagFilter.ready(cancel) },
    })
    tagFilter = createPaneTagFilter({
      getListingId: () => pane.listingId,
      getVolumeId: () => 'root',
      getCurrentPath: () => pane.path,
      getIncludeHidden: () => false,
      getRowsVersion: () => pane.rows,
      subscribeProgress: () => Promise.resolve(() => {}),
      filter,
      getSessionKind: () => null,
    })
  })
  flushSync()
  cleanups.push(dispose)
  return { pane, filter, tagFilter }
}
const cleanups: (() => void)[] = []

const row = (tagFilter: ReturnType<typeof createPaneTagFilter>, name: string) => {
  const found = tagFilter.rows?.find((r) => r.name === name)
  if (!found) throw new Error(`no ${name} row`)
  return found
}
const lastFilter = () => ipc.setListingNameFilter.mock.lastCall?.[1] as PaneFilter

describe('createPaneTagFilter', () => {
  beforeEach(() => {
    vi.clearAllMocks()
    cleanups.push(withCapabilities('colorTags'))
    here = [
      { name: 'Red', color: 6, count: 2 },
      { name: 'To do', color: 3, count: 1 },
    ]
    ipc.setListingWants.mockResolvedValue(null)
    ipc.getListingTags.mockImplementation(() => Promise.resolve(here))
    ipc.setListingNameFilter.mockImplementation((_id: string, asked: PaneFilter) =>
      Promise.resolve({
        accepted: true,
        totalCount: 1,
        hiddenCount: 0,
        newCursorIndex: null,
        newSelectedIndices: [],
        sequence: 1,
        unknownTags: asked.tags.filter((name) => !here.some((tag) => tagKey(tag.name) === tagKey(name))),
        usedFallback: false,
      }),
    )
  })
  afterEach(() => {
    for (const cleanup of cleanups.splice(0).reverse()) cleanup()
  })

  it('reads no tag for a name, and reads them from `tag:` on', async () => {
    const { filter, tagFilter } = setup()
    filter.append('t')
    await settle()
    expect(tagFilter.wantsTags).toBe(false)
    expect(ipc.getListingTags).not.toHaveBeenCalled()

    filter.replace('tag:')
    await settle()
    expect(tagFilter.wantsTags).toBe(true)
    expect(ipc.getListingTags).toHaveBeenCalled()
    expect(tagFilter.badge.hint).toEqual({ kind: 'typeTag', example: 'red' })
  })

  it('filters by a tag typed whole at once, before anything asked for the tags', async () => {
    const { filter, tagFilter } = setup()
    filter.replace('tag:RED report')
    await settle()
    expect(lastFilter()).toEqual({ name: 'report', tags: ['RED'], nameFallback: null })
    expect(tagFilter.isFilteringByTag).toBe(true)
    expect(tagFilter.badge.hint).toBeNull()
    expect(tagFilter.hold.active).toBe(false)
  })

  it('shows a typed tag as picked, and types a picked one', async () => {
    const { filter, tagFilter } = setup()
    tagFilter.setPopoverOpen(true)
    flushSync()
    await settle()
    filter.replace('tag:red')
    await settle()
    expect(row(tagFilter, 'Red').isPicked).toBe(true)

    tagFilter.toggle(row(tagFilter, 'To do'))
    await settle()
    expect(filter.pattern).toBe('tag:red,"To do" ')
    expect(lastFilter().tags).toEqual(['red', 'To do'])

    tagFilter.clearPicks()
    await settle()
    expect(filter.pattern).toBe('')
    expect(tagFilter.isFilteringByTag).toBe(false)
  })

  it('counts a pick at once, so a quick second one adds to it and a repeat takes it back', async () => {
    const { filter, tagFilter } = setup()
    tagFilter.setPopoverOpen(true)
    flushSync()
    await settle()

    // No answer came for the first pick yet.
    tagFilter.toggle(row(tagFilter, 'Red'))
    expect(row(tagFilter, 'Red').isPicked).toBe(true)
    tagFilter.toggle(row(tagFilter, 'To do'))
    expect(filter.pattern).toBe('tag:red,"To do" ')
    tagFilter.toggle(row(tagFilter, 'Red'))
    expect(filter.pattern).toBe('tag:"To do" ')

    await settle()
    expect(lastFilter().tags).toEqual(['To do'])
    expect(row(tagFilter, 'Red').isPicked).toBe(false)
  })

  it('keeps a picked tag in the list when its last file loses it', async () => {
    const { pane, filter, tagFilter } = setup()
    tagFilter.setPopoverOpen(true)
    filter.replace('tag:red')
    await settle()
    here = [{ name: 'To do', color: 3, count: 1 }]
    pane.rows += 1
    flushSync()
    await settle()
    expect(row(tagFilter, 'Red')).toMatchObject({ count: 0, isPicked: true, color: 6 })
  })

  it('starts filtering by a typed tag once a file gets it, and never sends it again for nothing', async () => {
    const { pane, filter, tagFilter } = setup()
    filter.replace('tag:teal')
    await settle()
    expect(tagFilter.isFilteringByTag).toBe(false)
    expect(tagFilter.badge.hint).toEqual({ kind: 'unknownTag', name: 'teal' })
    const sent = ipc.setListingNameFilter.mock.calls.length

    here = [...here, { name: 'Teal', color: 0, count: 1 }]
    pane.rows += 1
    flushSync()
    await settle()
    expect(ipc.setListingNameFilter).toHaveBeenCalledTimes(sent + 1)
    expect(lastFilter().tags).toEqual(['teal'])
    expect(tagFilter.isFilteringByTag).toBe(true)

    pane.rows += 1
    flushSync()
    await settle()
    expect(ipc.setListingNameFilter).toHaveBeenCalledTimes(sent + 1)
  })

  it('forgets the tags once nothing needs them, and on another listing', async () => {
    const { pane, tagFilter } = setup()
    tagFilter.setPopoverOpen(true)
    flushSync()
    await settle()
    expect(tagFilter.rows).toHaveLength(2)
    expect(tagFilter.isOpenOn('listing-1')).toBe(true)

    here = []
    pane.listingId = 'listing-2'
    flushSync()
    expect(tagFilter.rows).toBeNull()
    expect(tagFilter.isOpenOn('listing-1')).toBe(false)
    await settle()
    expect(tagFilter.hasNoTagsHere).toBe(true)

    tagFilter.setPopoverOpen(false)
    flushSync()
    expect(tagFilter.rows).toBeNull()
  })

  it('takes `tag:` as a name inside an archive, which holds no tags', async () => {
    const { pane, filter, tagFilter } = setup()
    pane.path = '/Users/test_user_1/bundle.zip/inner'
    flushSync()
    filter.replace('tag:red')
    await settle()
    expect(tagFilter.canFilterByTag()).toBe(false)
    expect(lastFilter()).toEqual({ name: 'tag:red', tags: [], nameFallback: null })
    expect(ipc.getListingTags).not.toHaveBeenCalled()
  })

  it('clears the filter when Esc ends the wait for the tags', async () => {
    ipc.getListingTags.mockReturnValue(new Promise(() => {}))
    const { filter, tagFilter } = setup()
    filter.replace('tag:red')
    await settle()
    expect(tagFilter.hold.active).toBe(true)
    expect(tagFilter.hold.cancel()).toBe(true)
    await settle()
    expect(filter.pattern).toBe('')
    expect(tagFilter.hold.active).toBe(false)
    expect(ipc.setListingNameFilter).not.toHaveBeenCalled()
  })
})
