// Search and Selection each own a recents store; a load failure has to say whose it was.

import { describe, expect, it, vi } from 'vitest'

const { warnByCategory } = vi.hoisted(() => ({ warnByCategory: new Map<string, ReturnType<typeof vi.fn>>() }))

vi.mock('#lib/logging/logger.js', () => ({
  getAppLogger: (feature: string) => {
    const warn = vi.fn()
    warnByCategory.set(feature, warn)
    return { debug: vi.fn(), info: vi.fn(), warn, error: vi.fn() }
  },
}))

import { createRecentItemsState } from './recent-items-state.svelte'

describe('createRecentItemsState', () => {
  it('logs a failed load under the owning dialog’s category', async () => {
    const searchStore = createRecentItemsState<string>({
      logCategory: 'search',
      getRecent: () => Promise.reject(new Error('db locked')),
    })
    const selectionStore = createRecentItemsState<string>({
      logCategory: 'selection',
      getRecent: () => Promise.reject(new Error('db locked')),
    })

    await searchStore.load()
    await selectionStore.load()

    expect(warnByCategory.get('search')).toHaveBeenCalledOnce()
    expect(warnByCategory.get('selection')).toHaveBeenCalledOnce()
  })

  it('reads again on every load, and shows the last list until the answer is there', async () => {
    const answers: ((entries: string[]) => void)[] = []
    const store = createRecentItemsState<string>({
      logCategory: 'search',
      getRecent: () => new Promise((resolve) => answers.push(resolve)),
    })
    const first = store.load()
    answers[0](['one'])
    await first

    const second = store.load()
    expect(store.getList()).toEqual(['one'])
    answers[1](['two', 'one'])
    await second
    expect(store.getList()).toEqual(['two', 'one'])
  })

  it('keeps the newest answer when an older read comes in late', async () => {
    const answers: ((entries: string[]) => void)[] = []
    const store = createRecentItemsState<string>({
      logCategory: 'search',
      getRecent: () => new Promise((resolve) => answers.push(resolve)),
    })
    const slow = store.load()
    const reopened = store.load()
    answers[1](['two', 'one'])
    await reopened
    answers[0](['one'])
    await slow
    expect(store.getList()).toEqual(['two', 'one'])

    // A row removed while a read is out stays removed.
    const beforeRemoval = store.load()
    store.setList(['two'])
    answers[2](['two', 'one'])
    await beforeRemoval
    expect(store.getList()).toEqual(['two'])
  })
})
