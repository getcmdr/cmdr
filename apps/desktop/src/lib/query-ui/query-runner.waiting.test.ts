/**
 * While typing, the rows on screen stay until the new text's answer is there, and until then
 * they count as nobody's answer. What takes them away at once instead: an emptied field,
 * another mode, scope, or drive, and a picked recent item.
 */

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import type { QueryDialogConfig } from './query-dialog-config'
import { createQueryRunner } from './query-runner.svelte'
import type { QueryRunner } from './query-runner-types'
import type { QueryAnswer } from './result-paging'
import { makeQueryDialogConfig, sampleEntries } from './test-helpers'

const OLD: QueryAnswer = { entries: sampleEntries(3), totalCount: 3 }
const NEW: QueryAnswer = { entries: [{ ...sampleEntries(1)[0], name: 'new.jpg', path: '/new.jpg' }], totalCount: 1 }

interface Rig {
  runner: QueryRunner
  config: QueryDialogConfig
  /** One per ask that's out, oldest first. */
  asks: { answer: (answer: QueryAnswer) => Promise<void>; fail: () => Promise<void> }[]
  type: (text: string) => void
  setScope: (place: { scope: string; folder?: string }) => void
  scrolled: () => number
}

const flush = () => vi.advanceTimersByTimeAsync(0)

/** A dialog listing `OLD` for `report`, by an auto-applied run. */
async function makeRig(): Promise<Rig> {
  const asks: Rig['asks'] = []
  let scrolled = 0
  let config = makeQueryDialogConfig({
    autoApplyDelayMs: () => 200,
    runQuery: () =>
      new Promise((resolve, reject) => {
        asks.push({
          answer: (answer) => (resolve(answer), flush().then(() => {})),
          fail: () => (reject(new Error('Query too broad')), flush().then(() => {})),
        })
      }),
  })
  const runner = createQueryRunner({
    getConfig: () => config,
    isAutoApplyEnabled: () => true,
    scrollCursorIntoView: () => (scrolled += 1),
  })
  const type = (text: string) => {
    config.state.setQueryFromUserInput(text)
    config.state.setLastDialogEvent('query-edited')
    runner.scheduleSearch()
  }
  const setScope: Rig['setScope'] = ({ scope, folder = '/Users/test' }) => {
    const extras = { ...config.filterChipsExtras, scope, defaultScope: { path: folder, label: '' } }
    config = { ...config, filterChipsExtras: extras }
  }
  type('report')
  await vi.advanceTimersByTimeAsync(200)
  await asks[0].answer(OLD)
  return { runner, config, asks, type, setScope, scrolled: () => scrolled }
}

beforeEach(() => vi.useFakeTimers())
afterEach(() => vi.useRealTimers())

describe('typing on', () => {
  it('keeps the rows until the new answer, and nobody may act on them meanwhile', async () => {
    const { runner, config, asks, type, scrolled } = await makeRig()
    expect(runner.rowsAreCurrent).toBe(true)

    type('report inv')
    expect(runner.rowsAreCurrent).toBe(false)
    expect(runner.answerDue).toBe(true)
    await vi.advanceTimersByTimeAsync(200)
    expect(config.state.getResults()).toEqual(OLD.entries)
    expect(runner.rowsAreCurrent).toBe(false)
    expect(runner.hasMoreResults).toBe(false)

    const before = scrolled()
    await asks[1].answer(NEW)
    expect(config.state.getResults()).toEqual(NEW.entries)
    expect(runner.rowsAreCurrent).toBe(true)
    expect(runner.answerDue).toBe(false)
    // The list wasn't rebuilt, so it has to be told to start at its top.
    expect(scrolled()).toBe(before + 1)
  })

  it('an answer that lands after another edit isn’t the new text’s', async () => {
    const { runner, config, asks, type } = await makeRig()
    type('report inv')
    await vi.advanceTimersByTimeAsync(200)
    type('report invoice')
    await asks[1].answer(NEW)
    expect(runner.rowsAreCurrent).toBe(false)
    expect(config.state.getLastRunQuery()).toBe('report inv')
    expect(config.state.getLastDialogEvent()).toBe('query-edited')
  })

  it('drops the rows when the new text’s run fails, since nothing answers it', async () => {
    const { runner, config, asks, type } = await makeRig()
    type('report inv')
    await vi.advanceTimersByTimeAsync(200)
    await asks[1].fail()
    expect(config.state.getResults()).toEqual([])
    expect(config.state.getTotalCount()).toBe(0)
    expect(runner.hasSearched).toBe(false)
    expect(runner.answerDue).toBe(false)
  })

  it('waits through an IME composition too', async () => {
    const { runner, config, type } = await makeRig()
    runner.handleCompositionStart()
    type('reportｐ')
    expect(runner.answerDue).toBe(true)
    expect(config.state.getResults()).toEqual(OLD.entries)
  })
})

describe('what clears the rows at once', () => {
  it('an emptied field, with or without a filter standing', async () => {
    for (const filter of ['any', 'gte'] as const) {
      const { runner, config, type } = await makeRig()
      config.state.setSizeFilter(filter)
      type('')
      expect(config.state.getResults()).toEqual([])
      expect(runner.hasSearched).toBe(false)
      expect(runner.answerDue).toBe(filter === 'gte')
    }
  })

  it('a filter change over an empty field keeps them: no text went away', async () => {
    const { config, runner, asks, type } = await makeRig()
    config.state.setSizeFilter('gte')
    type('')
    await vi.advanceTimersByTimeAsync(200)
    await asks[1].answer(NEW)
    config.state.setSizeFilter('lte')
    runner.scheduleSearch()
    expect(config.state.getResults()).toEqual(NEW.entries)
  })

  it.each(['regex', 'ai'] as const)('the mode, to %s', async (mode) => {
    const { runner, config } = await makeRig()
    config.state.switchMode(mode)
    runner.scheduleSearch()
    expect(config.state.getResults()).toEqual([])
    expect(runner.answerDue).toBe(mode === 'regex')
  })

  it.each([
    ['the scope', '/tmp', undefined],
    ['the folder or drive behind an empty scope', '', '/Volumes/testshare'],
  ])('%s', async (_what, scope, folder) => {
    const { runner, config, asks, type, setScope } = await makeRig()
    type('report inv')
    await vi.advanceTimersByTimeAsync(200)
    setScope({ scope, folder })
    runner.dropRowsFromElsewhere()
    expect(config.state.getResults()).toEqual([])
    // The ask that was out looked at the old place.
    await asks[1].answer(NEW)
    expect(config.state.getResults()).toEqual([])
  })

  it('leaves a search alone that already looks at the new place', async () => {
    const { runner, asks, setScope, config } = await makeRig()
    setScope({ scope: '/tmp' })
    void runner.executeQuery()
    runner.dropRowsFromElsewhere()
    await asks[1].answer(NEW)
    expect(config.state.getResults()).toEqual(NEW.entries)
  })
})

describe('a picked recent item', () => {
  it('never gets the rows of a search that was still out, nor runs by itself', async () => {
    const { runner, config, asks, type } = await makeRig()
    type('report inv')
    await vi.advanceTimersByTimeAsync(200)
    type('report invoice')
    config.state.setQuery('*.pdf')
    runner.forgetRun()
    await asks[1].answer(NEW)
    await vi.advanceTimersByTimeAsync(5_000)
    expect(asks).toHaveLength(2)
    expect(config.state.getResults()).toEqual([])
    expect(config.state.getIsSearching()).toBe(false)
    expect(runner.hasSearched).toBe(false)
  })

  it('isn’t overwritten by an AI translation that was still out', async () => {
    const { runner, config } = await makeRig()
    const apply = vi.fn(() => [])
    let answer: (value: { caveat: null; apply: () => string[] }) => void = () => {}
    config.translateAi = () => new Promise((resolve) => (answer = resolve))
    void runner.runAiSearch('big files')
    runner.forgetRun()
    answer({ caveat: null, apply })
    await flush()
    expect(apply).not.toHaveBeenCalled()
    expect(config.state.getIsSearching()).toBe(false)
  })
})
