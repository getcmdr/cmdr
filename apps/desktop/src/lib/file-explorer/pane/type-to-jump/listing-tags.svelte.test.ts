/** Reading a pane's tags for the filter: the wait and its Esc, a stale read, and a pane that moved on. */
import { beforeEach, describe, expect, it, vi } from 'vitest'

const { ipc } = vi.hoisted(() => ({ ipc: { getListingTags: vi.fn(), setListingWants: vi.fn() } }))
vi.mock('#lib/tauri-commands/index.js', () => ipc)

import type { ListingTag } from '#lib/ipc/bindings.js'
import { createListingTags } from './listing-tags.svelte'

const red: ListingTag = { name: 'Red', color: 6, count: 2 }
const blue: ListingTag = { name: 'Blue', color: 4, count: 1 }

/** A `getListingTags` whose every call waits for its own answer. */
function heldReads() {
  const answers: ((tags: ListingTag[]) => void)[] = []
  ipc.getListingTags.mockImplementation(
    () =>
      new Promise<ListingTag[]>((resolve) => {
        answers.push(resolve)
      }),
  )
  return answers
}

function setup() {
  const pane = { listingId: 'listing-1' }
  let cancelCover: () => void = () => {}
  const hold = {
    begin: vi.fn((_id: string, onCancel: () => void) => {
      cancelCover = onCancel
      return 1
    }),
    end: vi.fn(),
    release: vi.fn(),
  }
  const tags = createListingTags({ getListingId: () => pane.listingId, getIncludeHidden: () => false, hold })
  return {
    tags,
    hold,
    pane,
    pressEsc: () => {
      cancelCover()
    },
  }
}

const settle = () => new Promise((resolve) => setTimeout(resolve, 0))

describe('createListingTags', () => {
  beforeEach(() => {
    vi.clearAllMocks()
    ipc.setListingWants.mockResolvedValue(null)
    ipc.getListingTags.mockResolvedValue([red])
  })

  it('says the pane wants tags before it asks for them', async () => {
    const { tags } = setup()
    await tags.load()
    expect(ipc.setListingWants).toHaveBeenCalledWith('listing-1', { tags: true })
    expect(ipc.setListingWants.mock.invocationCallOrder[0]).toBeLessThan(ipc.getListingTags.mock.invocationCallOrder[0])
    expect(tags.known).toEqual([red])
  })

  it('holds a typed tag under the cover until the read is in, and never again', async () => {
    const answers = heldReads()
    const { tags, hold } = setup()
    const ready = tags.ready(vi.fn())
    await settle()
    expect(hold.begin).toHaveBeenCalledTimes(1)
    expect(hold.end).not.toHaveBeenCalled()

    answers[0]([red])
    await expect(ready).resolves.toBe(true)
    expect(hold.end).toHaveBeenCalledWith(1)

    await expect(tags.ready(vi.fn())).resolves.toBe(true)
    expect(hold.begin).toHaveBeenCalledTimes(1)
  })

  it('ends the wait on Esc, with the read still out', async () => {
    heldReads()
    const { tags, hold, pressEsc } = setup()
    const onCancel = vi.fn()
    const ready = tags.ready(onCancel)
    await settle()
    pressEsc()
    await expect(ready).resolves.toBe(false)
    expect(onCancel).toHaveBeenCalledTimes(1)
    expect(hold.end).toHaveBeenCalledWith(1)
  })

  it('lets the filter go out when the read is refused', async () => {
    ipc.getListingTags.mockRejectedValue({ type: 'superseded' })
    const { tags } = setup()
    await expect(tags.ready(vi.fn())).resolves.toBe(true)
    expect(tags.known).toBeNull()
  })

  it('reads again when the rows change during a read, and only once it has read', async () => {
    const answers = heldReads()
    const { tags } = setup()
    tags.refresh()
    expect(ipc.getListingTags).not.toHaveBeenCalled()

    void tags.load()
    await settle()
    answers[0]([red])
    await settle()
    tags.refresh()
    await settle()
    tags.refresh()
    answers[1]([red])
    await settle()
    answers[2]([red, blue])
    await settle()
    expect(ipc.getListingTags).toHaveBeenCalledTimes(3)
    expect(tags.known).toEqual([red, blue])
  })

  it("drops the answer for a listing the pane left, and reads the new one's", async () => {
    const answers = heldReads()
    const { tags, pane } = setup()
    void tags.load()
    await settle()
    pane.listingId = 'listing-2'
    tags.reset()
    void tags.load()
    await settle()
    answers[0]([red])
    await settle()
    expect(tags.known).toBeNull()
    answers[1]([blue])
    await settle()
    expect(tags.known).toEqual([blue])
  })
})
