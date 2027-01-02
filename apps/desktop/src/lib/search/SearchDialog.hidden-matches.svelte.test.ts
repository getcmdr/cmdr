/**
 * "N more matches are hidden in boring folders. [Show them]": the notice that makes the
 * "Hide boring folders" toggle visible where it bites.
 *
 * Regression anchor: the toggle (on by default) dropped every match inside a folder
 * named `dist`, `build`, `target`, and the rest with nothing on screen to say so, and a
 * user found it only by renaming a folder. Pins:
 *   - The count the backend reports for the toggle alone shows, and 0 shows nothing.
 *   - "Show them" turns the toggle off AND runs the search again with it off.
 *
 * Shared mount + IPC fixture: `test-search-dialog-harness.ts`.
 */

import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'
import { tick } from 'svelte'
import SearchDialog from './SearchDialog.svelte'
import { tString } from '#lib/intl/messages.svelte.js'
import { getExcludeSystemDirs, setQuery } from './search-state.svelte'
import {
  dispatchKey,
  mountDialog,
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

afterEach(unmountAllDialogs)

const searchEntry = {
  name: 'report.pdf',
  path: '/Users/test/report.pdf',
  parentPath: '~',
  isDirectory: false,
  size: 1,
  modifiedAt: 1,
  iconId: 'ext:pdf',
  shownSize: { logical: null, physical: null, smart: null, onDiskDiffers: false },
}

/** Let the run's round-trips (scope parse, the run, its terminal event) resolve. */
async function settle(): Promise<void> {
  for (let i = 0; i < 3; i++) {
    await tick()
    await new Promise((r) => setTimeout(r, 0))
  }
  await tick()
}

function notice(): HTMLElement | null {
  return document.body.querySelector<HTMLElement>('.hidden-matches')
}

function noticeText(): string {
  return (notice()?.textContent ?? '').replace(/\s+/g, ' ').trim()
}

async function runSearch(overlay: Element): Promise<void> {
  setQuery('report')
  dispatchKey(overlay, 'Enter')
  await settle()
}

describe('the hidden-in-boring-folders notice', () => {
  beforeEach(async () => {
    await resetSearchDialogTest({ autoApply: false })
    searchFilesMock.mockReset()
    searchFilesMock.mockResolvedValue({ entries: [], totalCount: 0 })
  })

  it('says how many matches the toggle hid, and offers them back', async () => {
    searchFilesMock.mockResolvedValue({ entries: [], totalCount: 0, hiddenInSystemDirs: 1234 })
    const { overlay } = await mountDialog()
    await runSearch(overlay)

    expect(noticeText()).toContain(tString('search.hiddenInBoringFolders.message', { count: 1234, countText: '1,234' }))
    expect(noticeText()).toContain(tString('search.hiddenInBoringFolders.show'))
  })

  it('stays quiet when the toggle hid nothing', async () => {
    const { overlay } = await mountDialog()
    await runSearch(overlay)

    expect(notice()).not.toBeNull()
    expect(noticeText()).toBe('')
  })

  it('"Show them" turns the toggle off and runs the search again with it off', async () => {
    searchFilesMock.mockResolvedValueOnce({ entries: [], totalCount: 0, hiddenInSystemDirs: 2 })
    const { overlay } = await mountDialog()
    await runSearch(overlay)
    expect(searchFilesMock).toHaveBeenCalledTimes(1)

    const show = notice()?.querySelector('button')
    if (!show) throw new Error('"Show them" not rendered')
    show.click()
    await settle()

    expect(getExcludeSystemDirs()).toBe(false)
    expect(searchFilesMock).toHaveBeenCalledTimes(2)
    const rerun = (searchFilesMock.mock.calls[1] as unknown[])[0] as { excludeSystemDirs?: boolean | null }
    expect(rerun.excludeSystemDirs).toBe(false)
    expect(noticeText()).toBe('')
  })

  it('goes quiet while the next text is searched, keeping its line, and comes back with the answer', async () => {
    await resetSearchDialogTest({ autoApply: true })
    const entries = [searchEntry]
    searchFilesMock.mockResolvedValue({ entries, totalCount: 1, hiddenInSystemDirs: 5 })
    const { overlay } = await mountDialog()
    await runSearch(overlay)
    expect(notice()?.classList.contains('is-waiting')).toBe(false)

    const input = overlay.querySelector<HTMLInputElement>('.query-bar input.text-field-control')
    if (!input) throw new Error('no query field')
    input.value = 'report inv'
    input.dispatchEvent(new Event('input', { bubbles: true }))
    await tick()
    expect(notice()?.classList.contains('is-waiting')).toBe(true)
    expect(noticeText()).toContain('5')
  })
})
