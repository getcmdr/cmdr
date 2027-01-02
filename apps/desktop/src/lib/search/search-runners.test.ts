/**
 * Search's two run paths and its pager: `loadMore` asks the question the last run SENT, so
 * a bar edited since without re-running can't splice another query's rows into the list.
 */

import { beforeEach, describe, expect, it, vi } from 'vitest'
import type { SearchQuery } from '#lib/tauri-commands/index.js'
import { createSearchRunners } from './search-runners'
import { withCapabilities } from '#lib/platform/test-platform.js'
import {
  applyHistoryEntry,
  clearSearchState,
  getHiddenInSystemDirs,
  recordAiTranslation,
  setHiddenInSystemDirs,
  setMode,
  setQuery,
} from './search-state.svelte'

const searchFiles = vi.fn((_query: SearchQuery) =>
  Promise.resolve({ entries: [], totalCount: 0, targetVolumeId: 'root' }),
)

vi.mock('#lib/tauri-commands/index.js', () => ({
  searchFiles: (query: SearchQuery) => searchFiles(query),
  parseSearchScope: () => Promise.resolve({ includePaths: [], excludePatterns: [] }),
  trackEvent: () => Promise.resolve(),
}))

// The live transport is Tauri events all the way down, and nothing here walks.
vi.mock('./live-search-source', () => ({
  createLiveSearchSource: () => ({ start: () => Promise.resolve(() => {}), cancel: () => {}, forgetRun: () => {} }),
}))

function makeRunners() {
  return createSearchRunners({ getDefaultScopePath: () => '/Users/test', onRunState: () => {} })
}

beforeEach(() => {
  clearSearchState()
  searchFiles.mockClear()
})

describe('loadMore', () => {
  it('has nothing to extend before a run', async () => {
    expect(await makeRunners().loadMore({ limit: 230 })).toBeNull()
    expect(searchFiles).not.toHaveBeenCalled()
  })

  it('asks the last run’s question again with the larger limit, not what the bar says now', async () => {
    const runners = makeRunners()
    setQuery('*.pdf')
    await runners.runQuery({ limit: 30 })
    // Edited, not re-run (auto-apply off, or still inside its debounce).
    setQuery('*.jpg')

    await runners.loadMore({ limit: 230 })

    expect(searchFiles).toHaveBeenCalledTimes(2)
    const [run, page] = searchFiles.mock.calls.map(([query]) => query)
    expect(run.limit).toBe(30)
    expect(page).toEqual({ ...run, limit: 230 })
    expect(page.namePattern).toBe('*.pdf')
  })

  it('still knows the last run’s question after the dialog closed and reopened (#2050)', async () => {
    setQuery('*.pdf')
    await makeRunners().runQuery({ limit: 30 })
    setQuery('*.jpg')

    // A reopen mounts a new dialog, with runners of its own.
    await makeRunners().loadMore({ limit: 230 })

    expect(searchFiles.mock.calls.at(-1)?.[0]).toMatchObject({ namePattern: '*.pdf', limit: 230 })
  })

  it.each([
    [
      '⌘N',
      () => {
        clearSearchState()
      },
    ],
    [
      'a picked recent search',
      () => {
        applyHistoryEntry({
          id: 'x',
          timestamp: 0,
          mode: 'filename',
          query: '*.png',
          filters: {},
          scope: '',
          caseSensitive: false,
          excludeSystemDirs: true,
          resultCount: 0,
        })
      },
    ],
  ])('has nothing to extend after %s', async (_name, forget) => {
    setQuery('*.pdf')
    await makeRunners().runQuery({ limit: 30 })
    forget()
    expect(await makeRunners().loadMore({ limit: 230 })).toBeNull()
  })

  it('has nothing to extend once the bar emptied, even when the run answers late', async () => {
    const runners = makeRunners()
    setQuery('*.pdf')
    const run = runners.runQuery({ limit: 30 })
    runners.forgetLastRun()
    await run
    expect(await runners.loadMore({ limit: 230 })).toBeNull()
  })

  it('keeps the shown rows’ question when a newer run throws', async () => {
    const runners = makeRunners()
    setQuery('*.pdf')
    await runners.runQuery({ limit: 30 })
    setQuery('*.jpg')
    searchFiles.mockRejectedValueOnce(new Error('no'))
    await expect(runners.runQuery({ limit: 30 })).rejects.toThrow('no')
    await runners.loadMore({ limit: 230 })
    expect(searchFiles.mock.calls.at(-1)?.[0].namePattern).toBe('*.pdf')
  })
})

describe('one index ask at a time', () => {
  const answer = (totalCount: number) => ({ entries: [], totalCount, targetVolumeId: 'root' })

  /** Makes the next index ask wait for the test to settle it. */
  function slowAsk() {
    let resolve!: (value: ReturnType<typeof answer>) => void
    let reject!: (reason: Error) => void
    const promise = new Promise<ReturnType<typeof answer>>((onAnswer, onError) => {
      resolve = onAnswer
      reject = onError
    })
    searchFiles.mockReturnValueOnce(promise)
    return { resolve, reject }
  }

  it('asks only the newest question once a slow answer is in', async () => {
    const first = slowAsk()
    const runners = makeRunners()
    const ask = (text: string) => {
      setQuery(text)
      return runners.runQuery({ limit: 30 })
    }
    const runs = [ask('re')]
    await vi.waitFor(() => {
      expect(searchFiles).toHaveBeenCalledTimes(1)
    })
    runs.push(ask('rep'), ask('repo'), ask('report'))
    first.resolve(answer(9))
    await Promise.all(runs)
    expect(searchFiles.mock.calls.map(([query]) => query.namePattern)).toEqual(['re', 'report'])
    await runners.loadMore({ limit: 230 })
    expect(searchFiles.mock.calls.at(-1)?.[0].namePattern).toBe('report')
  })

  it('goes on after an ask that failed', async () => {
    const first = slowAsk()
    const runners = makeRunners()
    setQuery('re')
    const failing = runners.runQuery({ limit: 30 })
    await vi.waitFor(() => {
      expect(searchFiles).toHaveBeenCalledTimes(1)
    })
    setQuery('report')
    const next = runners.runQuery({ limit: 30 })
    searchFiles.mockResolvedValueOnce(answer(3))
    first.reject(new Error('no'))
    await expect(failing).rejects.toThrow('no')
    expect((await next).totalCount).toBe(3)
  })

  it('leaves the note to the run that replaced it', async () => {
    const first = slowAsk()
    const runners = makeRunners()
    setQuery('re')
    const run = runners.runQuery({ limit: 30 })
    await vi.waitFor(() => {
      expect(searchFiles).toHaveBeenCalledTimes(1)
    })
    runners.forgetLastRun()
    setHiddenInSystemDirs(7)
    first.resolve(answer(1))
    await run
    expect(getHiddenInSystemDirs()).toBe(7)
  })
})

describe('emptying the bar', () => {
  it('takes the count of hidden matches along with the results it was about', () => {
    setHiddenInSystemDirs(7)
    makeRunners().forgetLastRun()
    expect(getHiddenInSystemDirs()).toBe(0)
  })
})

describe('a search by tag', () => {
  beforeEach(() => withCapabilities('colorTags'))

  /** What a run with the current state sends. */
  async function sent() {
    await makeRunners().runQuery({ limit: 30 })
    return searchFiles.mock.calls[0][0]
  }

  it('asks for the tags beside what is left of the name', async () => {
    setQuery('tag:red,"To do" *.pdf')
    expect(await sent()).toMatchObject({ tags: ['red', 'To do'], namePattern: '*.pdf', patternType: 'words' })
  })

  it('asks by tag alone, with no name at all', async () => {
    setQuery('tag:red')
    expect(await sent()).toMatchObject({ tags: ['red'], namePattern: null })
  })

  it('reads the tag word in front of a regular expression', async () => {
    setMode('regex')
    setQuery('tag:red ^a.*b$')
    expect(await sent()).toMatchObject({ tags: ['red'], namePattern: '^a.*b$', patternType: 'regex' })
  })

  it('reads the tags the AI asked for, and none out of the prompt', async () => {
    setMode('ai')
    setQuery('what is tag:blue')
    recordAiTranslation({ pattern: 'tag:red *.pdf', kind: 'glob', label: null })
    expect(await sent()).toMatchObject({ tags: ['red'], namePattern: '*.pdf', patternType: 'glob' })
  })

  it('says nothing of tags when the search names none', async () => {
    setQuery('*.pdf')
    expect(await sent()).not.toHaveProperty('tags')
  })
})

describe('the notes beside the rows', () => {
  const hiding = (count: number) => ({ entries: [], totalCount: 0, targetVolumeId: 'root', hiddenInSystemDirs: count })

  it('stay until the next answer, and go when it fails', async () => {
    const runners = makeRunners()
    setQuery('report')
    searchFiles.mockResolvedValueOnce(hiding(5))
    await runners.runQuery({ limit: 30 })

    searchFiles.mockResolvedValueOnce(hiding(2))
    const next = runners.runQuery({ limit: 30 })
    expect(getHiddenInSystemDirs()).toBe(5)
    await next
    expect(getHiddenInSystemDirs()).toBe(2)

    searchFiles.mockRejectedValueOnce(new Error('no'))
    await expect(runners.runQuery({ limit: 30 })).rejects.toThrow()
    expect(getHiddenInSystemDirs()).toBe(0)
  })
})
