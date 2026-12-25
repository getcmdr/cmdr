/**
 * Tests for `quick-filter-controller.svelte.ts`. They pin:
 * - a keystroke ships the pattern with the cursor's file and the BACKEND
 *   selection, and applies the answer with the `..` offset,
 * - a cursor the filter leaves out lands on the first match,
 * - keystrokes that land mid-flight collapse into one follow-up call carrying
 *   the latest pattern (one call in flight, latest wins),
 * - a keystroke the backend refuses (nothing would match) is dropped,
 * - Backspace edits (never refused), `clear` sends an empty filter, and `reset` forgets without IPC,
 * - an answer for a listing the pane has left is dropped.
 */
import { describe, it, expect, vi, beforeEach } from 'vitest'

const { ipc } = vi.hoisted(() => ({ ipc: { setListingNameFilter: vi.fn() } }))

vi.mock('#lib/tauri-commands/index.js', () => ({ setListingNameFilter: ipc.setListingNameFilter }))
vi.mock('#lib/logging/logger.js', () => ({
  getAppLogger: () => ({ warn: vi.fn(), info: vi.fn(), error: vi.fn(), debug: vi.fn() }),
}))

import { createQuickFilterController, type QuickFilterControllerDeps } from './quick-filter-controller.svelte'
import type { PaneFilter } from '#lib/ipc/bindings.js'
import { createListingUpdateQueue } from '../listing/listing-update-queue'

function setup(over: Partial<QuickFilterControllerDeps> = {}) {
  const apply = vi.fn()
  const deps: QuickFilterControllerDeps = {
    runListingUpdate: createListingUpdateQueue(),
    getListingId: () => 'listing-1',
    getLoading: () => false,
    getHasBackendListing: () => true,
    getIncludeHidden: () => false,
    getHasParent: () => true,
    getCursorFilename: () => 'charlie.pdf',
    getSelectedIndices: () => [0, 2, 3],
    apply,
    ...over,
  }
  return { ctl: createQuickFilterController(deps), apply }
}

/** The filter a pattern with no tag in it sends. */
const named = (name: string): PaneFilter => ({ name, tags: [], nameFallback: null })

const settle = () => new Promise((resolve) => setTimeout(resolve, 0))

describe('createQuickFilterController', () => {
  beforeEach(() => {
    vi.clearAllMocks()
    ipc.setListingNameFilter.mockResolvedValue({
      accepted: true,
      totalCount: 2,
      newCursorIndex: 1,
      newSelectedIndices: [0],
      unknownTags: [],
      usedFallback: false,
      sequence: 7,
    })
  })

  it('ships the pattern with backend indices and applies the answer with the parent offset', async () => {
    const { ctl, apply } = setup()
    ctl.append('p')
    await settle()

    // Frontend [0 (..), 2, 3] → backend [1, 2].
    expect(ipc.setListingNameFilter).toHaveBeenCalledWith('listing-1', named('p'), false, 'charlie.pdf', [1, 2], true)
    expect(apply).toHaveBeenCalledWith({ totalCount: 2, cursorIndex: 2, selectedIndices: [1], sequence: 7 })
    expect(ctl.pattern).toBe('p')
    expect(ctl.isActive()).toBe(true)
  })

  it('puts a cursor the filter leaves out on the first match', async () => {
    ipc.setListingNameFilter.mockResolvedValue({
      accepted: true,
      totalCount: 3,
      newCursorIndex: null,
      newSelectedIndices: [],
      unknownTags: [],
      usedFallback: false,
    })
    const { ctl, apply } = setup()
    ctl.append('x')
    await settle()
    expect(apply).toHaveBeenCalledWith({ totalCount: 3, cursorIndex: 1, selectedIndices: [] })
  })

  it('puts the cursor on `..` when nothing matches', async () => {
    ipc.setListingNameFilter.mockResolvedValue({
      accepted: true,
      totalCount: 0,
      newCursorIndex: null,
      newSelectedIndices: [],
      unknownTags: [],
      usedFallback: false,
    })
    const { ctl, apply } = setup()
    ctl.append('z')
    await settle()
    expect(apply).toHaveBeenCalledWith({ totalCount: 0, cursorIndex: 0, selectedIndices: [] })
  })

  it('collapses keystrokes typed mid-flight into one call with the latest pattern', async () => {
    let release: () => void = () => {}
    ipc.setListingNameFilter.mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          release = () => {
            resolve({
              accepted: true,
              totalCount: 5,
              newCursorIndex: null,
              newSelectedIndices: [],
              unknownTags: [],
              usedFallback: false,
              sequence: 1,
            })
          }
        }),
    )
    const { ctl } = setup()
    ctl.append('r')
    ctl.append('e')
    ctl.append('p')
    expect(ipc.setListingNameFilter).toHaveBeenCalledTimes(1)
    release()
    await settle()
    await settle()
    expect(ipc.setListingNameFilter).toHaveBeenCalledTimes(2)
    expect(ipc.setListingNameFilter.mock.calls[1][1]).toEqual(named('rep'))
  })

  it('replace puts a whole pattern on, the way ⌃S brings it back from Jump', async () => {
    const { ctl } = setup()
    ctl.replace('re')
    await settle()
    expect(ctl.pattern).toBe('re')
    expect(ipc.setListingNameFilter.mock.calls[0][1]).toEqual(named('re'))
  })

  it('replace does nothing where the pane has no listing to filter', async () => {
    const { ctl } = setup({ getHasBackendListing: () => false })
    expect(ctl.canFilter()).toBe(false)
    ctl.replace('re')
    await settle()
    expect(ctl.pattern).toBe('')
    expect(ipc.setListingNameFilter).not.toHaveBeenCalled()
  })

  it('drops a keystroke that would match nothing and keeps the rows', async () => {
    const { ctl, apply } = setup()
    ctl.append('t')
    ctl.append('s')
    await settle()
    await settle()
    expect(ctl.pattern).toBe('ts')
    apply.mockClear()

    ipc.setListingNameFilter.mockResolvedValueOnce({
      accepted: false,
      totalCount: 1,
      newCursorIndex: 0,
      newSelectedIndices: [],
      unknownTags: [],
      usedFallback: false,
    })
    ctl.append('t')
    await settle()
    expect(ipc.setListingNameFilter.mock.calls.at(-1)?.[5]).toBe(true)
    expect(ctl.pattern).toBe('ts')
    expect(apply).not.toHaveBeenCalled()
  })

  it.each(['etst', 'zetst'])('preserves valid characters in a rejected batch %s', async (suffix) => {
    const { ctl } = setup()
    ctl.append('o')
    await settle()
    const answers: Array<() => void> = []
    ipc.setListingNameFilter.mockImplementation(
      (_id: string, { name: typed }: PaneFilter) =>
        new Promise((resolve) =>
          answers.push(() => {
            resolve({
              accepted: ['one.txt', 'onet.txt', 'onets.txt'].some((name) => name.includes(typed)),
              totalCount: 1,
              newCursorIndex: 0,
              newSelectedIndices: [],
              unknownTags: [],
              usedFallback: false,
              sequence: 1,
            })
          }),
        ),
    )
    ctl.append('n')
    for (const char of suffix) ctl.append(char)
    for (let i = 0; i < 10 && answers.length > 0; i++) {
      answers.shift()?.()
      await settle()
    }
    expect(ctl.pattern).toBe('onets')
    expect(ipc.setListingNameFilter.mock.calls[2][1]).toEqual(named('on' + suffix))
  })

  it.each(['clear', 'backspace', 'reset', 'navigate', 'append'] as const)(
    'respects a newer %s during rejected-batch replay',
    async (action) => {
      let listingId = 'listing-1'
      const { ctl, apply } = setup({ getListingId: () => listingId })
      ctl.append('o')
      await settle()
      const answers: Array<() => void> = []
      ipc.setListingNameFilter.mockImplementation(
        (_id: string, { name }: PaneFilter) =>
          new Promise((resolve) =>
            answers.push(() => {
              resolve({
                accepted: 'onets.txt'.includes(name),
                totalCount: 1,
                newCursorIndex: 0,
                newSelectedIndices: [],
                unknownTags: [],
                usedFallback: false,
                sequence: 1,
              })
            }),
          ),
      )
      ctl.append('n')
      for (const char of 'etst') ctl.append(char)
      answers.shift()?.() // accept "on"
      await settle()
      answers.shift()?.() // refuse the batch, begin replaying "one"
      await settle()
      expect(ipc.setListingNameFilter.mock.calls.at(-1)?.[1]).toEqual(named('one'))
      apply.mockClear()
      if (action === 'append') ctl.append('.')
      else if (action === 'navigate') {
        listingId = 'listing-2'
        ctl.reset()
        ctl.append('t')
      } else ctl[action]()
      answers.shift()?.() // the stale replay answer
      await settle()
      if (action === 'reset' || action === 'navigate') expect(apply).not.toHaveBeenCalled()
      for (let i = 0; i < 10 && answers.length > 0; i++) {
        answers.shift()?.()
        await settle()
      }
      const expected = { clear: '', backspace: 'onets', reset: '', navigate: 't', append: 'onets.' }
      expect(ctl.pattern).toBe(expected[action])
      if (action === 'navigate') expect(ipc.setListingNameFilter.mock.calls.at(-1)?.[0]).toBe('listing-2')
    },
  )

  it('never refuses a shrinking pattern', async () => {
    const { ctl } = setup()
    ctl.append('a')
    await settle()
    ctl.backspace()
    await settle()
    expect(ipc.setListingNameFilter.mock.calls.at(-1)?.[5]).toBe(false)
  })

  it('edits with backspace and clears with an empty filter', async () => {
    const { ctl } = setup()
    ctl.append('a')
    await settle()
    ctl.append('b')
    await settle()
    ctl.backspace()
    await settle()
    expect(ipc.setListingNameFilter.mock.calls.at(-1)?.[1]).toEqual(named('a'))
    ctl.clear()
    await settle()
    expect(ipc.setListingNameFilter.mock.calls.at(-1)?.[1]).toEqual(named(''))
    expect(ctl.isActive()).toBe(false)
  })

  it('does nothing while loading or without a backend listing', async () => {
    setup({ getLoading: () => true }).ctl.append('a')
    setup({ getHasBackendListing: () => false }).ctl.append('a')
    await settle()
    expect(ipc.setListingNameFilter).not.toHaveBeenCalled()
  })

  it('drops an answer for a listing the pane has left', async () => {
    let listingId = 'listing-1'
    const { ctl, apply } = setup({ getListingId: () => listingId })
    ctl.append('a')
    listingId = 'listing-2'
    await settle()
    expect(apply).not.toHaveBeenCalled()
  })

  it('forgets the pattern on reset without IPC', () => {
    const { ctl } = setup()
    ctl.reset()
    expect(ctl.isActive()).toBe(false)
    expect(ipc.setListingNameFilter).not.toHaveBeenCalled()
  })

  it('keeps every character typed while a slow answer is on its way', async () => {
    // The review's 50k-file folder: each answer takes a while, the user types on.
    const answers: Array<(v: unknown) => void> = []
    ipc.setListingNameFilter.mockImplementation(() => new Promise((resolve) => answers.push(resolve)))
    const { ctl } = setup()
    for (const ch of '2030-') ctl.append(ch)
    expect(ctl.pattern).toBe('2030-')

    const ok = {
      accepted: true,
      totalCount: 9,
      newCursorIndex: 0,
      newSelectedIndices: [],
      unknownTags: [],
      usedFallback: false,
      sequence: 1,
    }
    answers[0](ok)
    await settle()
    expect(ipc.setListingNameFilter).toHaveBeenCalledTimes(2)
    expect(ipc.setListingNameFilter.mock.calls[1][1]).toEqual(named('2030-'))
    answers[1](ok)
    await settle()
    expect(ctl.pattern).toBe('2030-')
  })

  it('never lets a late refusal undo a newer clear', async () => {
    const { ctl } = setup()
    ctl.append('a')
    await settle() // "a" is the listing's filter now
    let refuse: (v: unknown) => void = () => {}
    ipc.setListingNameFilter.mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          refuse = resolve
        }),
    )
    ctl.append('z') // "az" matches nothing, but the answer is slow
    ctl.clear() // Esc while it's on its way
    refuse({
      accepted: false,
      totalCount: 2,
      newCursorIndex: 0,
      newSelectedIndices: [],
      unknownTags: [],
      usedFallback: false,
      sequence: null,
    })
    await settle()

    // The refusal of "az" must not bring "a" back: the clear goes out instead.
    expect(ctl.pattern).toBe('')
    expect(ipc.setListingNameFilter).toHaveBeenLastCalledWith(
      'listing-1',
      named(''),
      false,
      'charlie.pdf',
      [1, 2],
      false,
    )
  })

  describe('with tags', () => {
    const answer = (over: Record<string, unknown> = {}) => ({
      accepted: true,
      totalCount: 1,
      hiddenCount: 0,
      newCursorIndex: 0,
      newSelectedIndices: [],
      sequence: 1,
      unknownTags: [],
      usedFallback: false,
      ...over,
    })
    const filters = () => ipc.setListingNameFilter.mock.calls.map((call) => call[1] as PaneFilter)

    /** Tags whose read waits until `finish`, with the cancel its cover's Esc runs. */
    function heldTags() {
      let finish: (read: boolean) => void = () => {}
      const ready = vi.fn(
        (_onCancel: () => void) =>
          new Promise<boolean>((resolve) => {
            finish = resolve
          }),
      )
      return {
        tags: { canFilterByTag: () => true, ready },
        finish: (read: boolean) => {
          finish(read)
        },
        cancel: () => {
          ready.mock.lastCall?.[0]()
          finish(false)
        },
      }
    }

    beforeEach(() => {
      ipc.setListingNameFilter.mockResolvedValue(answer())
    })

    it('sends the tags and the name apart, and says which tags filter', async () => {
      ipc.setListingNameFilter.mockResolvedValue(answer({ unknownTags: ['teal'] }))
      const { ctl } = setup({ tags: { canFilterByTag: () => true, ready: () => Promise.resolve(true) } })
      ctl.replace('tag:Red,teal report')
      await settle()
      expect(filters()).toEqual([{ name: 'report', tags: ['Red', 'teal'], nameFallback: null }])
      expect(ctl.filteringTagKeys).toEqual(['red'])
    })

    it('says whether anything narrows the rows, which a tag nobody has and a name nothing matched do not', async () => {
      const { ctl } = setup({ tags: { canFilterByTag: () => true, ready: () => Promise.resolve(true) } })
      ipc.setListingNameFilter.mockResolvedValueOnce(answer({ usedFallback: true }))
      ctl.append('t')
      await settle()
      expect(ctl.isNarrowing).toBe(false)
      ipc.setListingNameFilter.mockResolvedValueOnce(answer({ unknownTags: ['teal'] }))
      ctl.replace('tag:teal')
      await settle()
      expect(ctl.isNarrowing).toBe(false)
      ctl.replace('tag:red')
      await settle()
      expect(ctl.isNarrowing).toBe(true)
      ctl.replace('report')
      expect(ctl.isSettled).toBe(false)
      await settle()
      expect([ctl.isSettled, ctl.isNarrowing]).toEqual([true, true])
      ctl.reset()
      expect(ctl.isNarrowing).toBe(false)
    })

    it('takes `tag:` as a name where the drive holds no tags', async () => {
      const ready = vi.fn()
      const { ctl } = setup({ tags: { canFilterByTag: () => false, ready } })
      ctl.replace('tag:"re')
      await settle()
      expect(filters()).toEqual([named('tag:"re')])
      expect(ready).not.toHaveBeenCalled()
      expect(ctl.isQuoteOpen()).toBe(false)
    })

    it('waits for the tags only once one is named', async () => {
      const held = heldTags()
      const { ctl } = setup({ tags: held.tags })
      ctl.replace('tag:"To')
      await settle()
      expect(ctl.isQuoteOpen()).toBe(true)
      expect(held.tags.ready).not.toHaveBeenCalled()

      ctl.replace('tag:red')
      await settle()
      expect(held.tags.ready).toHaveBeenCalledTimes(1)
      expect(filters().at(-1)?.tags).toEqual([])

      held.finish(true)
      await settle()
      expect(filters().at(-1)?.tags).toEqual(['red'])
    })

    it('clears the filter when Esc ends the wait', async () => {
      const held = heldTags()
      const { ctl } = setup({ tags: held.tags })
      ctl.replace('tag:red')
      await settle()
      held.cancel()
      await settle()
      expect(ctl.pattern).toBe('')
      expect(ipc.setListingNameFilter).not.toHaveBeenCalled()
    })

    it('drops a wait the pane left behind, and filters the new listing', async () => {
      let listingId = 'listing-1'
      const held = heldTags()
      const { ctl } = setup({ tags: held.tags, getListingId: () => listingId })
      ctl.replace('tag:red')
      await settle()
      listingId = 'listing-2'
      ctl.reset()
      ctl.append('a')
      held.finish(false)
      await settle()
      await settle()
      expect(filters()).toEqual([named('a')])
      expect(ctl.filteringTagKeys).toEqual([])
    })

    it('lets a pick empty the pane, where typing may not', async () => {
      const { ctl } = setup({ tags: { canFilterByTag: () => true, ready: () => Promise.resolve(true) } })
      ctl.append('x')
      await settle()
      ctl.pick('tag:green x')
      await settle()
      const refuses = ipc.setListingNameFilter.mock.calls.map((call) => call[5] as boolean)
      expect(refuses).toEqual([true, false])
      expect(ctl.pattern).toBe('tag:green x')
    })

    it('sends a pick before what was typed after it', async () => {
      const { ctl } = setup({ tags: { canFilterByTag: () => true, ready: () => Promise.resolve(true) } })
      ctl.pick('tag:red ')
      ctl.append('a')
      await settle()
      await settle()
      expect(filters().map((f) => f.name)).toEqual(['', 'a'])
    })

    it('says when no name held the letters `tag:` starts with, until the pattern goes on', async () => {
      ipc.setListingNameFilter.mockResolvedValue(answer({ usedFallback: true }))
      const { ctl } = setup({ tags: { canFilterByTag: () => true, ready: () => Promise.resolve(true) } })
      ctl.append('t')
      await settle()
      expect(filters()).toEqual([{ name: 't', tags: [], nameFallback: '' }])
      expect(ctl.usedFallback).toBe(true)
      ipc.setListingNameFilter.mockReturnValue(new Promise(() => {}))
      ctl.append('a')
      expect(ctl.usedFallback).toBe(false)
    })
  })
})
