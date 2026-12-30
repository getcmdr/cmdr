import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import type { FoundPlace, FoundPlaces, GoToPathResolution } from '#lib/ipc/bindings.js'
import { createFolderLookup, ENTER_LIMIT_MS, NAMED_HERE_HOLD_MS, SEARCH_ROW, type Pick } from './folder-lookup.svelte'

const place = (path: string): FoundPlace => ({
  path,
  kind: 'folder',
  name: [{ text: path, matched: false }],
  parent: [],
  digit: null,
  visited: true,
  here: false,
})
const found = (paths: string[], extra: Partial<FoundPlaces> = {}): FoundPlaces => ({
  rows: paths.map(place),
  more: false,
  visitsPending: false,
  ...extra,
})
const folder = (path: string): GoToPathResolution => ({ kind: 'directory', path, crossedLink: false })

/** A promise and the hands on it. */
function deferred<T>() {
  let resolve!: (value: T) => void
  let reject!: (reason: Error) => void
  const promise = new Promise<T>((res, rej) => {
    resolve = res
    reject = rej
  })
  return { promise, resolve, reject }
}

const settle = () => vi.advanceTimersByTimeAsync(0)

describe('the folder list between a keystroke and its answers', () => {
  const resolve = vi.fn<(text: string) => Promise<GoToPathResolution | null>>()
  const find = vi.fn<(text: string, here: GoToPathResolution | null, wait: boolean) => Promise<FoundPlaces>>()
  const picks: Pick[] = []

  let searchable = true

  function lookup() {
    return createFolderLookup({ resolve, find, canSearch: () => searchable, onPick: (pick) => picks.push(pick) })
  }
  const paths = (l: ReturnType<typeof lookup>) => l.rows.map((row) => row.path)

  beforeEach(() => {
    vi.useFakeTimers()
    picks.length = 0
    searchable = true
    resolve.mockReset().mockResolvedValue(null)
    find.mockReset().mockResolvedValue(found([]))
  })
  afterEach(() => {
    vi.useRealTimers()
  })

  it('highlights the first row, and Enter opens it', async () => {
    find.mockResolvedValue(found(['/a', '/b']))
    const list = lookup()
    void list.ask('  x ')
    await settle()
    expect(find).toHaveBeenCalledExactlyOnceWith('x', null, false)
    expect(list.selection).toBe(0)
    list.enter()
    expect(picks).toEqual([{ kind: 'place', place: place('/a') }])
  })

  it('with nothing found, highlights the file search', async () => {
    const list = lookup()
    void list.ask('zzz')
    await settle()
    expect(list.selection).toBe(SEARCH_ROW)
    list.enter()
    expect(picks).toEqual([{ kind: 'search', text: 'zzz' }])
  })

  it('goes around with ↑ and ↓, the search row last, and a page stops at the ends', async () => {
    find.mockResolvedValue(found(['/a', '/b']))
    const list = lookup()
    void list.ask('x')
    await settle()
    const visited = [-1, -1, -1, 1, 1, 1].map((by) => {
      list.move(by)
      return list.selection
    })
    expect(visited).toEqual([SEARCH_ROW, 1, 0, 1, SEARCH_ROW, 0])
    list.pageBy(1)
    expect(list.selection).toBe(SEARCH_ROW)
    list.pageBy(1)
    expect(list.selection).toBe(SEARCH_ROW)
    list.pageBy(-1)
    expect(list.selection).toBe(0)
  })

  describe('on a drive the file search has no answer for', () => {
    beforeEach(() => {
      searchable = false
    })

    it('↑ and ↓ stay among the folders', async () => {
      find.mockResolvedValue(found(['/a', '/b']))
      const list = lookup()
      void list.ask('x')
      await settle()
      const visited = [1, 1, -1].map((by) => {
        list.move(by)
        return list.selection
      })
      expect(visited).toEqual([1, 0, 1])
      list.pageBy(1)
      expect(list.selection).toBe(1)
    })

    it('with nothing found, Enter does nothing, also one pressed early', async () => {
      const list = lookup()
      void list.ask('zzz')
      list.move(1)
      list.enter()
      expect(list.waiting).toBe(true)
      await settle()
      expect(list.selection).toBeNull()
      expect(list.waiting).toBe(false)
      list.enter()
      list.move(-1)
      expect(list.waiting).toBe(false)
      expect(list.selection).toBeNull()
      expect(picks).toEqual([])
    })

    it('a search row that was highlighted when the pane moved there opens nothing', async () => {
      searchable = true
      const list = lookup()
      void list.ask('zzz')
      await settle()
      expect(list.selection).toBe(SEARCH_ROW)
      searchable = false
      expect(list.selection).toBeNull()
      list.enter()
      expect(picks).toEqual([])
    })
  })

  it('highlights nothing while the rows belong to older text', async () => {
    find.mockResolvedValueOnce(found(['/a']))
    const list = lookup()
    void list.ask('x')
    await settle()
    const next = deferred<FoundPlaces>()
    find.mockReturnValueOnce(next.promise)
    void list.ask('xy')
    await settle()
    expect(paths(list)).toEqual(['/a'])
    expect(list.selection).toBeNull()

    list.enter()
    expect(picks).toEqual([])
    expect(list.waiting).toBe(true)
    next.resolve(found(['/xy']))
    await settle()
    expect(picks).toEqual([{ kind: 'place', place: place('/xy') }])
  })

  it('keeps arrow presses made before the answer', async () => {
    find.mockResolvedValue(found(['/a', '/b', '/c']))
    const list = lookup()
    void list.ask('x')
    list.move(1)
    list.move(1)
    list.enter()
    await settle()
    expect(picks).toEqual([{ kind: 'place', place: place('/c') }])
  })

  it('drops an answer to older text, however late', async () => {
    const [old, current] = [deferred<FoundPlaces>(), deferred<FoundPlaces>()]
    find.mockReturnValueOnce(old.promise).mockReturnValueOnce(current.promise)
    const list = lookup()
    void list.ask('x')
    await settle()
    void list.ask('xy')
    await settle()
    current.resolve(found(['/new']))
    await settle()
    old.resolve(found(['/old']))
    await settle()
    expect(paths(list)).toEqual(['/new'])
  })

  describe('when the current folder is slow', () => {
    it('holds the first row for 200 ms, and the answer takes it', async () => {
      const here = deferred<GoToPathResolution | null>()
      resolve.mockReturnValue(here.promise)
      find.mockResolvedValue(found(['/here/x', '/a']))
      const list = lookup()
      void list.ask('x')
      await vi.advanceTimersByTimeAsync(NAMED_HERE_HOLD_MS - 1)
      expect(find).not.toHaveBeenCalled()
      here.resolve(folder('/here/x'))
      await settle()
      expect(find).toHaveBeenCalledExactlyOnceWith('x', folder('/here/x'), false)
      expect(list.phase).toBe('done')
    })

    it('after that adds it below, and neither the rows nor the highlight move', async () => {
      const here = deferred<GoToPathResolution | null>()
      resolve.mockReturnValue(here.promise)
      find.mockImplementation((_text, namedHere) =>
        Promise.resolve(found(namedHere ? ['/here/x', '/a', '/b'] : ['/a', '/b'])),
      )
      const list = lookup()
      void list.ask('x')
      await vi.advanceTimersByTimeAsync(NAMED_HERE_HOLD_MS)
      expect(paths(list)).toEqual(['/a', '/b'])
      expect(list.phase).toBe('adding')
      const answer = list.answer

      here.resolve(folder('/here/x'))
      await settle()
      expect(paths(list)).toEqual(['/a', '/b', '/here/x'])
      expect(list.selection).toBe(0)
      expect(list.answer).toBe(answer)
      list.enter()
      expect(picks).toEqual([{ kind: 'place', place: place('/a') }])
    })

    it('looks into it once at a time, for the newest text', async () => {
      const first = deferred<GoToPathResolution | null>()
      resolve.mockReturnValueOnce(first.promise)
      const list = lookup()
      for (const text of ['x', 'xy', 'xyz']) {
        void list.ask(text)
        await settle()
      }
      expect(resolve.mock.calls).toEqual([['x']])
      first.resolve(null)
      await settle()
      expect(resolve.mock.calls).toEqual([['x'], ['xyz']])
    })
  })

  describe('when the visited folders are slow', () => {
    it('asks again, and offers the file search only once nothing else can come', async () => {
      const late = deferred<FoundPlaces>()
      find.mockResolvedValueOnce(found([], { visitsPending: true })).mockReturnValueOnce(late.promise)
      const list = lookup()
      void list.ask('x')
      await settle()
      expect(find.mock.calls[1]).toEqual(['x', null, true])
      expect(list.selection).toBeNull()

      list.enter()
      expect(list.waiting).toBe(true)
      late.resolve(found(['/late']))
      await settle()
      expect(picks).toEqual([{ kind: 'place', place: place('/late') }])
    })

    it('an Enter gives up after its limit, and opens nothing later', async () => {
      const late = deferred<FoundPlaces>()
      find.mockResolvedValueOnce(found([], { visitsPending: true })).mockReturnValueOnce(late.promise)
      const list = lookup()
      void list.ask('x')
      await settle()
      list.enter()
      await vi.advanceTimersByTimeAsync(ENTER_LIMIT_MS)
      expect(list.waiting).toBe(false)
      late.resolve(found(['/late']))
      await settle()
      expect(picks).toEqual([])
      expect(list.selection).toBe(0)
    })

    it('typing on takes an early Enter back', () => {
      const list = lookup()
      find.mockReturnValue(deferred<FoundPlaces>().promise)
      void list.ask('x')
      list.enter()
      void list.ask('xy')
      expect(list.waiting).toBe(false)
    })
  })

  it('a call that breaks down is an empty answer', async () => {
    resolve.mockRejectedValue(new Error('bridge'))
    find.mockRejectedValue(new Error('bridge'))
    const list = lookup()
    void list.ask('x')
    await settle()
    expect(list.phase).toBe('done')
    expect(list.selection).toBe(SEARCH_ROW)
  })

  it('clearing drops what was still coming', async () => {
    const answer = deferred<FoundPlaces>()
    find.mockReturnValue(answer.promise)
    const list = lookup()
    void list.ask('x')
    await settle()
    list.clear()
    answer.resolve(found(['/a']))
    await settle()
    expect(list.rows).toEqual([])
    expect(list.selection).toBeNull()
  })
})
