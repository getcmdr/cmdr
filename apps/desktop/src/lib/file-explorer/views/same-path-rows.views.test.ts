/**
 * A share the OS mounted can list two files under ONE path (`café` stored composed and
 * decomposed, which macOS spells alike). Rows were keyed by path alone, and a repeated key
 * makes Svelte throw, in release builds too: the whole pane was replaced by its reload panel.
 */

import { describe, expect, it, vi } from 'vitest'
import { fileEntry, mountFullList } from './test-full-list'
import { mountBriefList } from './test-brief-list'

vi.mock('#lib/tauri-commands/index.js', async () =>
  (await import('./test-file-list-mocks')).tauriCommandsMock({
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

const twin = 'cafe\u0301.txt'
const entries = [
  fileEntry({ name: twin, size: 15 }),
  fileEntry({ name: twin, size: 9 }),
  fileEntry({ name: 'plain.txt' }),
]

describe.each([
  { name: 'FullList', mount: () => mountFullList({ entries }) },
  { name: 'BriefList', mount: () => mountBriefList({ entries }) },
])('$name with two rows on one path', ({ mount }) => {
  it('shows a row for each', async () => {
    const list = await mount()
    expect(list.rowNames()).toEqual([twin, twin, 'plain.txt'])
  })
})
