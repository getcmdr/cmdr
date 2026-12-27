/**
 * "Show all in main window" and "Go to file": the two ways a result gets acted on.
 *
 * Pins:
 *   - The primary action mints a snapshot, stores it, pins the last-attempt ref, hands the
 *     id to the host, and closes.
 *   - Both actions persist ONE recent-search entry (opening a picture is the third add point:
 *     `SearchDialog.images.svelte.test.ts`), and an
 *     AI-mode snapshot is labelled with the user's prompt, not the translated pattern.
 *   - With no results the button stays visible and disabled, not yanked from the layout.
 *
 * Shared mount + IPC fixture: `test-search-dialog-harness.ts`.
 */

import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'
import { tick } from 'svelte'
import SearchDialog from './SearchDialog.svelte'
import { setCaseSensitive, setQuery, setMode } from './search-state.svelte'
import {
  addRecentSearchMock,
  dispatchKey,
  flushAi,
  mountDialog,
  resetSearchDialogTest,
  searchFilesMock,
  seedResults,
  setAutoApplyForTest,
  testSettings,
  unmountAllDialogs,
  useSearchDialog,
  footerButton,
} from './test-search-dialog-harness'
import { SAMPLE_ENTRY } from '#lib/query-ui/test-helpers.js'
import { SNAPSHOT_ENTRIES_CAP } from './snapshot-store.svelte'

vi.mock('#lib/tauri-commands/index.js', async () => (await import('./test-search-dialog-harness')).tauriCommandsMock())
vi.mock('../../routes/viewer/media-view', async () => (await import('./test-search-dialog-harness')).mediaViewMock())
vi.mock('#lib/settings/index.js', async () => (await import('./test-search-dialog-harness')).settingsMock())
vi.mock('#lib/indexing/index.js', async () => (await import('./test-search-dialog-harness')).indexingMock())
vi.mock('#lib/icon-cache.js', async () => (await import('./test-search-dialog-harness')).iconCacheMock())

useSearchDialog(SearchDialog)

afterEach(unmountAllDialogs)

describe('SearchDialog "Open in pane"', () => {
  beforeEach(async () => {
    await resetSearchDialogTest()
    addRecentSearchMock.mockClear()
    // Reset the snapshot store so each test sees a fresh `sr-1` id.
    const { _resetForTesting } = await import('./snapshot-store.svelte')
    _resetForTesting()
  })

  it('calls onOpenInPane with the new snapshot id, persists to recent searches, and closes the dialog', async () => {
    let openedId: string | null = null
    let openedInPlace: boolean | null = null
    let closed = false
    const { cleanup } = await mountDialog({
      onClose: () => {
        closed = true
      },
      onShowAllInMainWindow: (id, options) => {
        openedId = id
        openedInPlace = options.inPlace
      },
    })
    setQuery('*.pdf')
    setMode('filename')
    await seedResults()
    await tick()

    // Find and click the "Open in pane" footer button.
    const btn = footerButton('Show all in main window') as HTMLButtonElement
    expect(btn).not.toBeNull()
    btn.click()
    // Let the (sync) handler run and any micro-tasks resolve.
    await tick()
    await Promise.resolve()

    expect(openedId).toMatch(/^sr-\d+$/)
    expect(closed).toBe(true)
    // ⌥⏎ keeps the searched folder one tab away; only quick find replaces it in place.
    expect(openedInPlace).toBe(false)
    expect(addRecentSearchMock).toHaveBeenCalledTimes(1)
    const firstCall = addRecentSearchMock.mock.calls[0] as unknown[] | undefined
    expect(firstCall).toBeDefined()
    const entry = firstCall?.[0] as { mode: string; query: string; resultCount: number }
    expect(entry.mode).toBe('filename')
    expect(entry.query).toBe('*.pdf')
    expect(entry.resultCount).toBe(1)

    cleanup()
  })

  it('fills the pane with every hit, not the handful of rows the dialog lists', async () => {
    // The dialog asks for 30 rows, which is all it can usefully render. The pane holds
    // thousands, so the promotion asks the index again with the row ceiling raised.
    // Without this the user who searched 112 JPGs to delete them got 30 of them.
    let openedId: string | null = null
    const { cleanup } = await mountDialog({
      onShowAllInMainWindow: (id) => {
        openedId = id
      },
    })
    setQuery('*.jpg')
    setMode('filename')
    await seedResults()
    // The dialog is showing one row out of 112 found.
    const { setTotalCount } = await import('./search-state.svelte')
    setTotalCount(112)
    await tick()

    const everyHit = Array.from({ length: 112 }, (_, i) => ({
      name: `light-${String(i)}.jpg`,
      path: `/Users/test/Lights/light-${String(i)}.jpg`,
      parentPath: '/Users/test/Lights',
      isDirectory: false,
      size: 2048,
      modifiedAt: 1_700_000_000,
      iconId: 'ext:jpg',
      shownSize: { logical: null, physical: null, smart: null, onDiskDiffers: false },
    }))
    searchFilesMock.mockResolvedValueOnce({ entries: everyHit, totalCount: 112 })

    const btn = footerButton('Show all in main window') as HTMLButtonElement
    btn.click()
    await tick()
    await Promise.resolve()
    await tick()

    const askedFor = searchFilesMock.mock.calls.at(-1)?.[0] as { limit: number } | undefined
    expect(askedFor?.limit).toBe(SNAPSHOT_ENTRIES_CAP)

    const { getSnapshot } = await import('./snapshot-store.svelte')
    expect(openedId).not.toBeNull()
    const snap = getSnapshot(openedId as unknown as string)
    expect(snap?.entries.length).toBe(112)
    expect(snap?.totalCount).toBe(112)

    cleanup()
  })

  /** Edits the bar the way typing does, so the auto-apply debounce is armed. */
  function typeQuery(overlay: Element, value: string): void {
    const input = overlay.querySelector<HTMLInputElement>('.query-bar input.text-field-control')
    if (!input) throw new Error('query input not found')
    input.value = value
    input.dispatchEvent(new Event('input', { bubbles: true }))
  }

  const pdfRows = (count: number) =>
    Array.from({ length: count }, (_, i) => ({
      ...SAMPLE_ENTRY,
      name: `${String(i)}.pdf`,
      path: `/a/${String(i)}.pdf`,
    }))

  it('shows everything the last run found, under its own name, after an edit nobody ran (#2050)', async () => {
    setAutoApplyForTest(false)
    const opened: string[] = []
    const { overlay, cleanup } = await mountDialog({ onShowAllInMainWindow: (id) => opened.push(id) })
    setQuery('*.pdf')
    searchFilesMock.mockResolvedValueOnce({ entries: pdfRows(30), totalCount: 112 })
    dispatchKey(overlay, 'Enter')
    await flushAi()
    searchFilesMock.mockClear()
    typeQuery(overlay, '*.jpg')
    setCaseSensitive(true)
    searchFilesMock.mockResolvedValueOnce({ entries: pdfRows(112), totalCount: 112 })

    footerButton('Show all in main window')?.click()
    await flushAi()

    expect(searchFilesMock.mock.calls).toHaveLength(1)
    expect(searchFilesMock.mock.calls[0][0]).toMatchObject({ namePattern: '*.pdf', limit: SNAPSHOT_ENTRIES_CAP })
    const { getSnapshot } = await import('./snapshot-store.svelte')
    expect(getSnapshot(opened[0])).toMatchObject({ label: '*.pdf', query: '*.pdf', caseSensitive: false })
    expect(addRecentSearchMock).toHaveBeenCalledExactlyOnceWith(
      expect.objectContaining({ query: '*.pdf', caseSensitive: false, resultCount: 112 }),
    )
    cleanup()
  })

  it('remembers the search that found the file, not an edit nobody ran ("Go to file")', async () => {
    const { cleanup } = await mountDialog()
    setQuery('*.pdf')
    await seedResults()
    setQuery('*.jpg')
    await tick()
    footerButton('Go to file')?.click()
    expect(addRecentSearchMock).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ query: '*.pdf' }))
    cleanup()
  })

  it.each(['the button', '⌥⏎'])('runs a search still waiting on its debounce first, from %s', async (how) => {
    const opened: string[] = []
    const { overlay, cleanup } = await mountDialog({ onShowAllInMainWindow: (id) => opened.push(id) })
    setQuery('*.pdf')
    await seedResults()
    await tick()
    typeQuery(overlay, '*.jpg')
    searchFilesMock.mockResolvedValueOnce({ entries: pdfRows(1), totalCount: 1, targetVolumeId: 'root' })

    if (how === '⌥⏎') {
      overlay.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', altKey: true, bubbles: true }))
    } else {
      footerButton('Show all in main window')?.click()
    }
    await flushAi()

    const { getSnapshot } = await import('./snapshot-store.svelte')
    expect(getSnapshot(opened[0])).toMatchObject({ label: '*.jpg', entries: [{ path: '/a/0.pdf' }] })
    expect(opened).toHaveLength(1)
    cleanup()
  })

  it('persists to recent searches when the user opens a single result ("Go to file")', async () => {
    let navigatedTo: string | null = null
    const { cleanup } = await mountDialog({
      onNavigate: (path: string) => {
        navigatedTo = path
      },
    })
    setQuery('*.pdf')
    setMode('filename')
    await seedResults()
    await tick()

    // "Go to file" (the secondary footer action) opens the cursor result in the active pane.
    // The host's `onNavigate` is what closes the dialog, so we don't assert close here.
    const btn = footerButton('Go to file') as HTMLButtonElement
    expect(btn).not.toBeNull()
    btn.click()
    await tick()
    await Promise.resolve()

    // Opening a result is a signal-rich act, so the search is remembered (mirrors "Open in pane").
    expect(addRecentSearchMock).toHaveBeenCalledTimes(1)
    const firstCall = addRecentSearchMock.mock.calls[0] as unknown[] | undefined
    const entry = firstCall?.[0] as { mode: string; query: string; resultCount: number }
    expect(entry.mode).toBe('filename')
    expect(entry.query).toBe('*.pdf')
    expect(entry.resultCount).toBe(1)
    expect(navigatedTo).toBe('/Users/test/docs/doc.pdf')

    cleanup()
  })

  it('shows the path as plain text: nothing in it to click or Tab to, and a click acts on the row', async () => {
    const onNavigate = vi.fn()
    const { overlay, cleanup } = await mountDialog({ onNavigate })
    setQuery('*.pdf')
    setMode('filename')
    await seedResults()
    await tick()

    const path = overlay.querySelector<HTMLElement>('.result-row .result-path')
    expect(path?.querySelector('.sr-only')?.textContent).toBe('/Users/test/docs')
    expect(path?.querySelectorAll('a, button, input, [role], [tabindex], [data-path]')).toHaveLength(0)

    // Every element in the cell passes its click on to the row, as the name does.
    const parts = [...(path?.querySelectorAll<HTMLElement>('*') ?? [])]
    expect(parts.length).toBeGreaterThan(0)
    for (const part of parts) {
      onNavigate.mockClear()
      part.click()
      expect(onNavigate).toHaveBeenCalledExactlyOnceWith('/Users/test/docs/doc.pdf')
    }
    cleanup()
  })

  it('stores the snapshot in the snapshot store under the returned id', async () => {
    let openedId: string | null = null
    const { cleanup } = await mountDialog({
      onShowAllInMainWindow: (id) => {
        openedId = id
      },
    })
    setQuery('foo')
    setMode('filename')
    // Rows from a phone's search: every action on the pane's rows dispatches against
    // the volume the snapshot carries, so it has to be the one the rows came from.
    await seedResults('adb-r58m')
    await tick()

    const btn = footerButton('Show all in main window') as HTMLButtonElement
    btn.click()
    await tick()

    const { getSnapshot, getLastAttemptId } = await import('./snapshot-store.svelte')
    expect(openedId).not.toBeNull()
    // `openedId` is mutated through the onShowAllInMainWindow callback above; TS
    // narrowing doesn't follow that, so we assert non-null after the expect.
    const snap = getSnapshot(openedId as unknown as string)
    expect(snap).toBeDefined()
    expect(snap?.mode).toBe('filename')
    expect(snap?.entries.length).toBe(1)
    expect(snap?.volumeId).toBe('adb-r58m')
    // The "last attempt" slot is pinned to the new id (refcount-wise).
    expect(getLastAttemptId()).toBe(openedId as unknown as string)

    cleanup()
  })

  it('uses the original AI prompt for the snapshot label when in AI mode', async () => {
    testSettings.aiProvider = 'cloud'
    let openedId: string | null = null
    const { cleanup } = await mountDialog({
      onShowAllInMainWindow: (id) => {
        openedId = id
      },
    })
    const { setLastAiPrompt } = await import('./search-state.svelte')
    setMode('ai')
    setQuery('*.pdf') // AI translation overwrote the natural-language query
    setLastAiPrompt('find my pdf invoices')
    await seedResults()
    await tick()

    const btn = footerButton('Show all in main window') as HTMLButtonElement
    btn.click()
    await tick()

    const { getSnapshot } = await import('./snapshot-store.svelte')
    expect(openedId).not.toBeNull()
    const snap = getSnapshot(openedId as unknown as string)
    expect(snap?.label).toBe('find my pdf invoices')

    cleanup()
  })

  it('renders the Show all button disabled and does nothing when there are no results', async () => {
    let opened = false
    const { cleanup } = await mountDialog({
      onShowAllInMainWindow: () => {
        opened = true
      },
    })
    // No results seeded.
    await tick()
    // The button stays VISIBLE when resultCount === 0, just rendered disabled. Yanking
    // it would jump the layout while the user is mid-thought.
    const btn = footerButton('Show all in main window')
    expect(btn).not.toBeNull()
    expect(btn?.disabled).toBe(true)
    btn?.click()
    expect(opened).toBe(false)
    cleanup()
  })
})
