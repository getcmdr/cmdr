/**
 * "Don't use the index", the icon in the Search-in popover: a backup for one search when the
 * index is wrong. Pins:
 *   - It's a named toggle with a pressed state, and Enter sends it, with room for every row.
 *   - While it's on nothing runs by itself: a debounced run answers from the index.
 *   - It's off again when the dialog opens next, and after an agent filled the dialog in.
 *   - It never reaches the recent searches.
 *
 * Shared mount + IPC fixture: `test-search-dialog-harness.ts`.
 */

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { tick } from 'svelte'
import SearchDialog from './SearchDialog.svelte'
import { tString } from '#lib/intl/messages.svelte.js'
import type { SearchQuery } from '#lib/tauri-commands/index.js'
import {
  applySearchPrefill,
  buildSearchQuery,
  readRunInputs,
  setPendingIndexVolumeId,
  setQuery,
} from './search-state.svelte'
import {
  dispatchKey,
  mountDialog,
  prepareSearchIndexMock,
  resetSearchDialogTest,
  searchFilesMock,
  unmountAllDialogs,
  useSearchDialog,
} from './test-search-dialog-harness'

vi.mock('#lib/tauri-commands/index.js', async () => (await import('./test-search-dialog-harness')).tauriCommandsMock())
vi.mock('../../routes/viewer/media-view', async () => (await import('./test-search-dialog-harness')).mediaViewMock())
vi.mock('#lib/settings/index.js', async () => (await import('./test-search-dialog-harness')).settingsMock())
vi.mock('#lib/indexing/index.js', async () => (await import('./test-search-dialog-harness')).indexingMock())
vi.mock('#lib/icon-cache.js', async () => (await import('./test-search-dialog-harness')).iconCacheMock())

useSearchDialog(SearchDialog)

beforeEach(async () => {
  await resetSearchDialogTest()
  searchFilesMock.mockReset()
  searchFilesMock.mockResolvedValue({ entries: [], totalCount: 0 })
})

afterEach(() => {
  vi.useRealTimers()
  unmountAllDialogs()
})

async function settle(): Promise<void> {
  for (let i = 0; i < 10; i++) {
    await tick()
    await Promise.resolve()
  }
}

/** Opens the Search-in popover and answers its toggle. */
async function openToggle(): Promise<HTMLButtonElement> {
  const chips = Array.from(document.body.querySelectorAll<HTMLButtonElement>('.chip-filter'))
  chips.find((chip) => chip.textContent.trim().startsWith(tString('queryUi.filters.chip.scope')))?.click()
  await tick()
  const name = tString('queryUi.scope.toggle.skipIndex')
  const toggle = document.body.querySelector<HTMLButtonElement>(`.ui-popover button[aria-label="${name}"]`)
  if (!toggle) throw new Error('the toggle is not in the popover')
  return toggle
}

/** Clicks the control labeled with `key`, wherever in the dialog or its popover it is. */
function dispatchButton(key: Parameters<typeof tString>[0]): void {
  const label = tString(key)
  const button = Array.from(document.body.querySelectorAll<HTMLButtonElement>('button')).find((candidate) =>
    candidate.textContent.trim().startsWith(label),
  )
  if (!button) throw new Error(`no button says ${label}`)
  button.click()
}

const asked = (): SearchQuery[] => searchFilesMock.mock.calls.map(([query]) => query as SearchQuery)

describe('"Don’t use the index"', () => {
  it('is a toggle that shows its state, and Enter sends it', async () => {
    const { overlay } = await mountDialog()
    setQuery('report')
    const toggle = await openToggle()
    expect(toggle.textContent.trim()).toBe('')
    expect(toggle.getAttribute('aria-pressed')).toBe('false')

    toggle.click()
    await tick()
    expect(toggle.getAttribute('aria-pressed')).toBe('true')
    dispatchKey(overlay, 'Enter')
    await settle()

    expect(asked()).toHaveLength(1)
    expect(asked()[0]).toMatchObject({ namePattern: 'report', skipIndex: true, limit: 10_000 })
  })

  it('hands Enter back to the search when there are results already', async () => {
    const entry = { name: 'report.txt', path: '/Users/test/report.txt', parentPath: '/Users/test', isDirectory: false }
    searchFilesMock.mockResolvedValue({ entries: [entry as never], totalCount: 1 })
    const { overlay } = await mountDialog()
    setQuery('report')
    dispatchKey(overlay, 'Enter')
    await settle()
    ;(await openToggle()).click()
    await tick()
    dispatchKey(overlay, 'Enter')
    await settle()

    expect(asked().map((query) => query.skipIndex ?? false)).toEqual([false, true])
  })

  // Nothing re-runs by itself while the toggle is on, so rows on screen answer the filters before the change.
  it.each([
    ['a scope', 'queryUi.scope.thisVolume'],
    ['a type', 'queryUi.filters.type.folders'],
    ['a mode', 'queryUi.mode.regex.label'],
  ] as const)('keeps Enter for the search after %s changed over its results', async (_what, control) => {
    const entry = { name: 'report.txt', path: '/Users/test/report.txt', parentPath: '/Users/test', isDirectory: false }
    searchFilesMock.mockResolvedValue({ entries: [entry as never], totalCount: 1 })
    const { overlay } = await mountDialog()
    setQuery('report')
    ;(await openToggle()).click()
    await tick()
    dispatchKey(overlay, 'Enter')
    await settle()
    expect(asked()).toHaveLength(1)

    dispatchButton(control)
    await tick()
    dispatchKey(overlay, 'Enter')
    await settle()
    expect(asked().map((query) => query.skipIndex ?? false)).toEqual([true, true])
  })

  it('runs nothing by itself while it’s on, and searches the index again once it’s off', async () => {
    await mountDialog()
    setQuery('report')
    const toggle = await openToggle()
    vi.useFakeTimers()
    toggle.click()
    await vi.advanceTimersByTimeAsync(5_000)
    expect(asked()).toHaveLength(0)

    toggle.click()
    await vi.advanceTimersByTimeAsync(5_000)
    expect(asked()).toHaveLength(1)
    expect(asked()[0].skipIndex).toBeUndefined()
  })

  it('keeps Enter for the search when an answer of the index lands after it was turned on', async () => {
    const entry = { name: 'report.txt', path: '/Users/test/report.txt', parentPath: '/Users/test', isDirectory: false }
    let land: (answer: unknown) => void = () => {}
    searchFilesMock.mockImplementationOnce(() => new Promise((resolve) => (land = resolve as typeof land)))
    const { overlay } = await mountDialog()
    setQuery('report')
    const toggle = await openToggle()
    vi.useFakeTimers()
    // On and off again: the way to a debounced run with the popover open.
    toggle.click()
    toggle.click()
    await vi.advanceTimersByTimeAsync(5_000)
    expect(asked()).toHaveLength(1)

    toggle.click()
    land({ entries: [entry], totalCount: 1 })
    await vi.advanceTimersByTimeAsync(0)
    dispatchKey(overlay, 'Enter')
    await vi.advanceTimersByTimeAsync(0)
    await settle()
    expect(asked().map((query) => query.skipIndex ?? false)).toEqual([false, true])
  })

  it('starts nothing when the index finishes loading', async () => {
    let land: (answer: { ready: boolean; entryCount: number }) => void = () => {}
    prepareSearchIndexMock.mockImplementationOnce(() => new Promise((resolve) => (land = resolve)))
    setPendingIndexVolumeId('root')
    await mountDialog()
    setQuery('report')
    ;(await openToggle()).click()
    await tick()
    land({ ready: true, entryCount: 5 })
    await settle()
    expect(asked()).toHaveLength(0)
  })

  it('is off when the dialog opens next', async () => {
    const { cleanup } = await mountDialog()
    ;(await openToggle()).click()
    await tick()
    expect(buildSearchQuery().skipIndex).toBe(true)
    cleanup()

    await mountDialog()
    expect((await openToggle()).getAttribute('aria-pressed')).toBe('false')
    expect(buildSearchQuery().skipIndex).toBeUndefined()
  })

  it('is no part of what an agent asks for, nor of a recent search', async () => {
    await mountDialog()
    ;(await openToggle()).click()
    await tick()
    expect(readRunInputs()).not.toHaveProperty('skipIndex')

    applySearchPrefill({ query: 'report', autoRun: true })
    expect(buildSearchQuery().skipIndex).toBeUndefined()
  })
})
