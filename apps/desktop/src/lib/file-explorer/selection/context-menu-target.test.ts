/**
 * The size rule behind the file context menu's header line.
 *
 * What's worth pinning here is every path to "show no size": the header must show a
 * name alone rather than a number the user would read as a settled fact.
 */

import { afterEach, describe, it, expect } from 'vitest'
import {
  contextMenuCountText,
  contextMenuHoldsArchive,
  contextMenuSizeBytes,
  contextMenuSelectionSizeBytes,
  contextMenuSizeText,
} from './context-menu-target'
import { _setLocaleForTests } from '#lib/intl/locale.js'
import type { ListingStats } from '../types'

function statsOf(over: Partial<ListingStats> = {}): ListingStats {
  return {
    totalFiles: 10,
    totalDirs: 2,
    totalSize: 10_000,
    totalPhysicalSize: 10_000,
    totalSmartSize: 10_000,
    selectedFiles: 3,
    selectedDirs: 0,
    selectedSize: 3_355_443,
    selectedPhysicalSize: 3_355_443,
    selectedSmartSize: 3_355_443,
    ...over,
  }
}

/** A row whose shown sizes all equal `size` (or none, for `null`). */
function row(isDirectory: boolean, size: number | null) {
  return { isDirectory, shownSize: { logical: size, physical: size, smart: size, onDiskDiffers: false } }
}

describe('contextMenuHoldsArchive', () => {
  const file = (path: string) => ({ path, isDirectory: false })

  it('takes an archive among other rows', () => {
    expect(contextMenuHoldsArchive([file('/dir/notes.txt'), file('/dir/photos.zip')])).toBe(true)
  })

  it('takes a document only when it is the one row', () => {
    expect(contextMenuHoldsArchive([file('/dir/report.docx')])).toBe(true)
    expect(contextMenuHoldsArchive([file('/dir/report.docx'), file('/dir/notes.txt')])).toBe(false)
  })

  it('takes no folder, even one named like an archive', () => {
    expect(contextMenuHoldsArchive([{ path: '/dir/photos.zip', isDirectory: true }])).toBe(false)
    expect(contextMenuHoldsArchive([])).toBe(false)
  })
})

describe('contextMenuSizeBytes', () => {
  it('totals the rows it is given', () => {
    expect(contextMenuSizeBytes([row(false, 100), row(false, 23)])).toBe(123)
  })

  it('answers with the one size for one row', () => {
    expect(contextMenuSizeBytes([row(false, 2_100_000)])).toBe(2_100_000)
  })

  it('counts the size the row shows under the size setting (smart by default)', () => {
    // A tiny file in a 4 KiB block shows its content size; the header follows the row.
    const tiny = { isDirectory: false, shownSize: { logical: 10, physical: 4_096, smart: 10, onDiskDiffers: false } }
    expect(contextMenuSizeBytes([tiny])).toBe(10)
  })

  it('has no answer for no rows', () => {
    expect(contextMenuSizeBytes([])).toBeNull()
  })

  it('has no answer once a folder is involved', () => {
    // A folder's size is its subtree's, which the index may still be walking; the pane
    // shows `<dir>` rather than a number, and the header must not disagree.
    expect(contextMenuSizeBytes([row(true, 4096)])).toBeNull()
    expect(contextMenuSizeBytes([row(false, 100), row(true, 4096)])).toBeNull()
  })

  it('has no answer when a row has no size yet', () => {
    // ❌ Not a partial sum: it would silently understate the pile.
    expect(contextMenuSizeBytes([row(false, 100), row(false, null)])).toBeNull()
    expect(contextMenuSizeBytes([row(false, 100), { isDirectory: false }])).toBeNull()
  })
})

describe('contextMenuSelectionSizeBytes', () => {
  it('takes the selection total off the listing stats', () => {
    expect(contextMenuSelectionSizeBytes(statsOf())).toBe(3_355_443)
  })

  it('has no answer without stats', () => {
    expect(contextMenuSelectionSizeBytes(null)).toBeNull()
  })

  it('has no answer while the backend has sent no selected size', () => {
    expect(
      contextMenuSelectionSizeBytes(
        statsOf({ selectedSize: null, selectedPhysicalSize: null, selectedSmartSize: null }),
      ),
    ).toBeNull()
  })

  it('has no answer once a folder is selected', () => {
    expect(contextMenuSelectionSizeBytes(statsOf({ selectedDirs: 1 }))).toBeNull()
  })
})

describe('contextMenuSizeText', () => {
  it('renders the size the way the pane column does', () => {
    // Defaults: dynamic unit, SI base.
    expect(contextMenuSizeText(3_355_443)).toBe('3.36 MB')
  })

  it('renders nothing at all when there is no size', () => {
    expect(contextMenuSizeText(null)).toBeUndefined()
  })
})

describe('contextMenuCountText', () => {
  afterEach(() => {
    _setLocaleForTests(null)
  })

  it('words the count with its noun', () => {
    _setLocaleForTests('en-US')
    expect(contextMenuCountText(3)).toBe('3 items')
  })

  it('groups a large count and picks the noun the way the active locale does', () => {
    // The whole reason the wording crosses IPC rather than being built in Rust: both the
    // separator and the plural form are the locale's, and `crate::intl`'s `menu_t` is a
    // table lookup with neither number formatting nor a plural engine.
    _setLocaleForTests('en-US')
    expect(contextMenuCountText(12_345)).toBe('12,345 items')
    _setLocaleForTests('de-DE')
    expect(contextMenuCountText(12_345)).toBe('12.345 Objekte')
  })

  it('has no wording below two, where the header shows a filename instead', () => {
    _setLocaleForTests('en-US')
    expect(contextMenuCountText(1)).toBeUndefined()
    expect(contextMenuCountText(0)).toBeUndefined()
  })
})
