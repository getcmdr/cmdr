/**
 * `autoColumnWidthsOf`: the one answer the header popup, View > Auto set column widths,
 * and the palette command read for whether a tab's column widths are the user's to set.
 */
import { describe, expect, it, vi } from 'vitest'

vi.mock('#lib/tauri-commands/index.js', async (importOriginal) => ({
  ...(await importOriginal<typeof import('#lib/tauri-commands/index.js')>()),
  updateAutoColumnWidthsMenu: vi.fn(),
}))

import { autoColumnWidthsOf } from './column-widths-menu-sync.svelte'

const manual = { mode: 'manual', widths: { name: 200, ext: 40, size: 70, date: 120 } } as const

describe('autoColumnWidthsOf', () => {
  it('reads the mode in Full view', () => {
    expect(autoColumnWidthsOf({ viewMode: 'full', path: '/Users/test', columnWidths: { mode: 'auto' } })).toBe(true)
    expect(autoColumnWidthsOf({ viewMode: 'full', path: '/Users/test', columnWidths: manual })).toBe(false)
  })

  it('has no answer in Brief view', () => {
    expect(autoColumnWidthsOf({ viewMode: 'brief', path: '/Users/test', columnWidths: manual })).toBeNull()
  })

  it('has no answer on a search-results pane', () => {
    expect(
      autoColumnWidthsOf({ viewMode: 'full', path: 'search-results://abc', columnWidths: { mode: 'auto' } }),
    ).toBeNull()
  })
})
