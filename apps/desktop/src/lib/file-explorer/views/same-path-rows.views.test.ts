/**
 * A share the OS mounted can list two files under ONE path (`café` stored composed and
 * decomposed, which macOS spells alike). Rows were keyed by path alone, and a repeated key
 * makes Svelte throw, in release builds too: the whole pane was replaced by its reload panel.
 * Whatever else finds a row by path has to pick one of the two.
 */

import { describe, expect, it, vi } from 'vitest'
import { fileEntry, mountFullList } from './test-full-list'
import { mountBriefList } from './test-brief-list'
import { createRenameState } from '../rename/rename-state.svelte'
import { indexOfEntry } from './file-list-utils'

vi.mock('#lib/tauri-commands/index.js', async () =>
  (await import('./test-file-list-mocks')).tauriCommandsMock({
    notifyDialogOpened: () => Promise.resolve(),
    notifyDialogClosed: () => Promise.resolve(),
    getBriefColumnTextWidths: () => Promise.resolve({ status: 'ok', data: { widths: [], missingCodePoints: [] } }),
  }),
)
vi.mock('#lib/icon-cache.js', async () => (await import('./test-file-list-mocks')).iconCacheMock())
vi.mock('#lib/indexing/index-state.svelte.js', async () => (await import('./test-file-list-mocks')).indexStateMock())
vi.mock('#lib/settings/reactive-settings.svelte.js', async () =>
  (await import('./test-file-list-mocks')).reactiveSettingsMock({
    getBriefColumnWidthMode: () => 'paneWidth',
    getBriefColumnWidthMaxPx: () => 400,
  }),
)
vi.mock('#lib/settings/settings-store.js', async () =>
  (await import('./test-file-list-mocks')).settingsStoreMock({
    'advanced.virtualizationBufferColumns': 2,
  }),
)

interface RowProps {
  cursorIndex?: number
  renameState?: ReturnType<typeof createRenameState>
  hasParent?: boolean
}

const twin = 'cafe\u0301.txt'
const entries = [
  fileEntry({ name: twin, size: 15 }),
  fileEntry({ name: twin, size: 9 }),
  fileEntry({ name: 'plain.txt' }),
]

describe.each([
  { name: 'FullList', mount: (props = {}) => mountFullList({ entries, props }) },
  { name: 'BriefList', mount: (props = {}) => mountBriefList({ entries, props }) },
] satisfies {
  name: string
  mount: (props?: RowProps) => Promise<{ rows: () => HTMLElement[]; rowNames: () => string[] }>
}[])('$name with two rows on one path', ({ mount }) => {
  it('shows a row for each', async () => {
    const list = await mount()
    expect(list.rowNames()).toEqual([twin, twin, 'plain.txt'])
  })

  it.each([0, 1])('opens the rename field on the row under the cursor alone (row %i)', async (cursorIndex) => {
    const renameState = createRenameState()
    renameState.activate({
      path: entries[0].path,
      originalName: twin,
      parentPath: '/root',
      isDirectory: false,
      nameKind: 'file',
      initiator: 'user',
    })
    const list = await mount({ cursorIndex, renameState, hasParent: false })
    const editing = list.rows().map((row) => row.querySelector('.col-rename, .rename-slot') !== null)
    expect(editing).toEqual([cursorIndex === 0, cursorIndex === 1, false])
  })
})

describe('indexOfEntry with two rows on one path', () => {
  it("is the cursor's row, so a chained rename steps past the pair", () => {
    const range = { start: 0, end: entries.length }
    expect(indexOfEntry(entries[0].path, true, entries, range, 2)).toBe(2)
    expect(indexOfEntry(entries[0].path, true, entries, range, 1)).toBe(1)
    expect(indexOfEntry(entries[0].path, true, entries, range, 3)).toBe(1)
  })
})
