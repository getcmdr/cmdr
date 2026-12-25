/**
 * The empty dialog's `tag:` example: it's the only thing on screen that says ⌘F finds files by
 * Finder tag. Pins that it's there under the system's own name for red, that a click searches for
 * that tag, and that opening the dialog asks the backend for no names (they're read at launch).
 *
 * Shared mount + IPC fixture: `test-search-dialog-harness.ts`.
 */

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { tick } from 'svelte'
import SearchDialog from './SearchDialog.svelte'
import { setSystemTagColorNamesForTest } from '#lib/file-explorer/selection/system-color-tags.svelte.js'
import { withCapabilities } from '#lib/platform/test-platform.js'
import {
  mountDialog,
  resetSearchDialogTest,
  searchFilesMock,
  unmountAllDialogs,
  useSearchDialog,
} from './test-search-dialog-harness'

const getSystemTagColorNames = vi.hoisted(() => vi.fn())

vi.mock('#lib/tauri-commands/index.js', async () => ({
  ...(await import('./test-search-dialog-harness')).tauriCommandsMock(),
  getSystemTagColorNames,
}))
vi.mock('../../routes/viewer/media-view', async () => (await import('./test-search-dialog-harness')).mediaViewMock())
vi.mock('#lib/settings/index.js', async () => (await import('./test-search-dialog-harness')).settingsMock())
vi.mock('#lib/indexing/index.js', async () => (await import('./test-search-dialog-harness')).indexingMock())
vi.mock('#lib/icon-cache.js', async () => (await import('./test-search-dialog-harness')).iconCacheMock())

useSearchDialog(SearchDialog)

beforeEach(() => withCapabilities('colorTags'))
beforeEach(async () => {
  await resetSearchDialogTest()
  searchFilesMock.mockClear()
})
afterEach(() => {
  unmountAllDialogs()
  setSystemTagColorNamesForTest([])
})

function exampleChips(): HTMLButtonElement[] {
  return Array.from(document.body.querySelectorAll<HTMLButtonElement>('.example-chip'))
}

describe("the search dialog's tag example", () => {
  it('shows the red tag as this Mac names it, and a click searches for it', async () => {
    setSystemTagColorNamesForTest([], 'Rot')
    await mountDialog()
    const chip = exampleChips().at(-1)
    expect(chip?.textContent.trim()).toBe('Aa tag:rot')

    chip?.click()
    await vi.waitFor(() => {
      expect(searchFilesMock).toHaveBeenCalledWith(expect.objectContaining({ tags: ['rot'] }))
    })
    expect(getSystemTagColorNames).not.toHaveBeenCalled()
  })

  it("leaves the example out while the name isn't known, and brings it in once it is", async () => {
    await mountDialog()
    expect(exampleChips().some((chip) => chip.textContent.includes('tag:'))).toBe(false)

    setSystemTagColorNamesForTest([], 'Red')
    await tick()
    expect(exampleChips().at(-1)?.textContent.trim()).toBe('Aa tag:red')
  })
})
