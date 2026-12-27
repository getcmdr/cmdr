/**
 * Tests for `compare-by-content.ts` (⇧F3). They pin:
 * - two selected files in the focused pane open the window, in selection order, with the focused pane's volume,
 * - otherwise each pane's cursor file opens it, each with its own pane's volume id,
 * - every refusal is a toast and opens nothing: a third file, a folder, a missing cursor file,
 *   a pane with no folder listing (search results),
 * - a selection read that refused (the rows didn't settle) is silent: that read already said why.
 */
import { describe, it, expect, vi, beforeEach } from 'vitest'

const { openCompareWindow, addToast, readPressedRows, getSelectionEntries } = vi.hoisted(() => ({
  openCompareWindow: vi.fn(() => Promise.resolve()),
  addToast: vi.fn(),
  readPressedRows: vi.fn(),
  getSelectionEntries: vi.fn(),
}))

vi.mock('#lib/file-compare/open-compare.js', () => ({ openCompareWindow }))
vi.mock('#lib/tauri-commands/index.js', () => ({ getSelectionEntries }))
vi.mock('#lib/ui/toast/index.js', () => ({ addToast }))
vi.mock('../pane/listing/pressed-rows', () => ({ readPressedRows }))
vi.mock('#lib/intl/messages.svelte.js', () => ({ tString: (key: string) => key }))
vi.mock('#lib/logging/logger.js', () => ({
  getAppLogger: () => ({ warn: vi.fn(), info: vi.fn(), error: vi.fn(), debug: vi.fn() }),
}))

import { compareByContent } from './compare-by-content'
import type { FilePaneAPI } from '../pane/types'

interface Entry {
  path: string
  name: string
  isDirectory: boolean
}
const file = (name: string): Entry => ({ path: `/test/${name}`, name, isDirectory: false })
const folder: Entry = { path: '/test/dir', name: 'dir', isDirectory: true }

function pane(options: { volumeId: string; listingId?: string; cursor?: Entry | null }) {
  return {
    getListingId: () => options.listingId ?? 'listing-1',
    getVolumeId: () => options.volumeId,
    refreshCursorEntry: vi.fn(() => Promise.resolve(options.cursor ?? null)),
  }
}

function deps(left: ReturnType<typeof pane>, right: ReturnType<typeof pane>, focused: 'left' | 'right' = 'left') {
  return {
    getPaneRef: (side: 'left' | 'right') => (side === 'left' ? left : right) as unknown as FilePaneAPI,
    getFocusedPane: () => focused,
    getShowHiddenFiles: () => false,
  }
}

const noSelection = { kind: 'none' }
const selected = (...entries: Entry[]) => ({ kind: 'read', value: entries, onSelection: true })

beforeEach(() => {
  vi.clearAllMocks()
  readPressedRows.mockResolvedValue(noSelection)
})

describe('two selected files', () => {
  it('opens them in selection order on the focused pane’s volume, ignoring the cursors', async () => {
    readPressedRows.mockResolvedValue(selected(file('a.txt'), file('b.txt')))
    const left = pane({ volumeId: 'vol-left', cursor: file('x.txt') })
    const right = pane({ volumeId: 'vol-right', cursor: file('y.txt') })

    await compareByContent(deps(left, right, 'right'))

    expect(openCompareWindow).toHaveBeenCalledWith(
      { path: '/test/a.txt', volumeId: 'vol-right' },
      { path: '/test/b.txt', volumeId: 'vol-right' },
    )
    expect(left.refreshCursorEntry).not.toHaveBeenCalled()
    expect(addToast).not.toHaveBeenCalled()
  })

  it('reads the selection with the checked, no-cursor-fallback press', async () => {
    await compareByContent(deps(pane({ volumeId: 'root' }), pane({ volumeId: 'root' })))
    expect(readPressedRows).toHaveBeenCalledTimes(1)
    expect(readPressedRows.mock.calls[0][2]).toEqual({ cursorFallback: false })
  })
})

describe('cursor files', () => {
  it('opens the cursor file of each pane with its own volume id', async () => {
    const left = pane({ volumeId: 'vol-left', cursor: file('l.txt') })
    const right = pane({ volumeId: 'vol-right', cursor: file('r.txt') })

    await compareByContent(deps(left, right))

    expect(openCompareWindow).toHaveBeenCalledWith(
      { path: '/test/l.txt', volumeId: 'vol-left' },
      { path: '/test/r.txt', volumeId: 'vol-right' },
    )
  })

  it('falls back to the cursors when one file is selected', async () => {
    readPressedRows.mockResolvedValue(selected(file('only.txt')))
    const left = pane({ volumeId: 'root', cursor: file('l.txt') })
    const right = pane({ volumeId: 'root', cursor: file('r.txt') })

    await compareByContent(deps(left, right))

    expect(openCompareWindow).toHaveBeenCalledWith(
      { path: '/test/l.txt', volumeId: 'root' },
      { path: '/test/r.txt', volumeId: 'root' },
    )
  })
})

describe('refusals', () => {
  it('toasts and opens nothing for a third selected file', async () => {
    readPressedRows.mockResolvedValue(selected(file('a'), file('b'), file('c')))
    await compareByContent(deps(pane({ volumeId: 'root' }), pane({ volumeId: 'root' })))
    expect(addToast).toHaveBeenCalledWith(
      'compare.entry.tooMany',
      expect.objectContaining({ level: 'info', timeoutMs: 15_000 }),
    )
    expect(openCompareWindow).not.toHaveBeenCalled()
  })

  it('toasts for a folder under a cursor', async () => {
    const left = pane({ volumeId: 'root', cursor: folder })
    const right = pane({ volumeId: 'root', cursor: file('r.txt') })
    await compareByContent(deps(left, right))
    expect(addToast).toHaveBeenCalledWith(
      'compare.entry.directory',
      expect.objectContaining({ level: 'info', timeoutMs: 15_000 }),
    )
    expect(openCompareWindow).not.toHaveBeenCalled()
  })

  it('toasts for a selected folder', async () => {
    readPressedRows.mockResolvedValue(selected(file('a'), folder))
    await compareByContent(deps(pane({ volumeId: 'root' }), pane({ volumeId: 'root' })))
    expect(addToast).toHaveBeenCalledWith(
      'compare.entry.directory',
      expect.objectContaining({ level: 'info', timeoutMs: 15_000 }),
    )
  })

  it('toasts when a pane has no file under its cursor', async () => {
    const left = pane({ volumeId: 'root', cursor: file('l.txt') })
    const right = pane({ volumeId: 'root', cursor: null })
    await compareByContent(deps(left, right))
    expect(addToast).toHaveBeenCalledWith(
      'compare.entry.needsTwoFiles',
      expect.objectContaining({ level: 'info', timeoutMs: 15_000 }),
    )
    expect(openCompareWindow).not.toHaveBeenCalled()
  })

  it('toasts for a pane with no folder listing, such as search results', async () => {
    const left = pane({ volumeId: 'search-results', listingId: '', cursor: file('l.txt') })
    const right = pane({ volumeId: 'root', cursor: file('r.txt') })
    await compareByContent(deps(left, right))
    expect(addToast).toHaveBeenCalledWith(
      'compare.entry.unsupportedPane',
      expect.objectContaining({ level: 'info', timeoutMs: 15_000 }),
    )
    expect(openCompareWindow).not.toHaveBeenCalled()
  })

  it('stays silent when the selection read refused: it already said why', async () => {
    readPressedRows.mockResolvedValue({ kind: 'refused' })
    await compareByContent(deps(pane({ volumeId: 'root' }), pane({ volumeId: 'root' })))
    expect(addToast).not.toHaveBeenCalled()
    expect(openCompareWindow).not.toHaveBeenCalled()
  })

  it('toasts when reading the panes throws', async () => {
    readPressedRows.mockRejectedValue(new Error('boom'))
    await compareByContent(deps(pane({ volumeId: 'root' }), pane({ volumeId: 'root' })))
    expect(addToast).toHaveBeenCalledWith('compare.entry.couldNotRead', expect.objectContaining({ level: 'info' }))
  })
})
