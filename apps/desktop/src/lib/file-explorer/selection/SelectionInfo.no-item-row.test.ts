/**
 * Brief's footer on a row with no item behind it (the Servers list's "Add server…" row):
 * there's no name, size, or date to show, so it shows Full's count line instead of going
 * blank. Decided by "no entry under the cursor", ❌ never by list kind, so every list with
 * such a row gets it. A real item, `..` included, keeps Brief's cursor-item line.
 */

import { describe, it, expect, vi } from 'vitest'
import { mount } from 'svelte'
import type { FileEntry, ListingStats } from '../types'
import SelectionInfo from './SelectionInfo.svelte'

vi.mock('#lib/indexing/index-state.svelte.js', () => ({
  isVolumeScanning: () => false,
  isVolumeAggregating: () => false,
  getWalkedGround: () => [],
}))

vi.mock('#lib/settings/reactive-settings.svelte.js', () => ({
  formatFileSize: (n: number) => `${String(n)} B`,
  formatDateTime: () => '2026-03-14 10:30',
  formattedDate: () => ({ text: '', segments: [] }),
  getSizeDisplayMode: () => 'smart',
  getFileSizeUnit: () => 'bytes',
  getFileSizeFormat: () => 'binary',
}))

function stats(overrides: Partial<ListingStats> = {}): ListingStats {
  return {
    totalFiles: 0,
    totalDirs: 5,
    totalSize: 0,
    totalPhysicalSize: 0,
    totalSmartSize: 0,
    selectedFiles: null,
    selectedDirs: null,
    selectedSize: null,
    selectedPhysicalSize: null,
    selectedSmartSize: null,
    ...overrides,
  }
}

function dirEntry(name: string): FileEntry {
  return {
    name,
    path: `/test/${name}`,
    isDirectory: true,
    isSymlink: false,
    permissions: 0o755,
    owner: '',
    group: '',
    iconId: 'dir',
  }
}

function render(props: Record<string, unknown>): HTMLElement {
  const target = document.createElement('div')
  document.body.appendChild(target)
  mount(SelectionInfo, {
    target,
    props: {
      viewMode: 'brief',
      volumeId: 'network',
      entry: null,
      stats: stats(),
      selectedCount: 0,
      effectiveSortBy: 'name',
      showVolumeSpace: false,
      ...props,
    },
  })
  return target
}

describe('SelectionInfo in Brief on a row with no item behind it', () => {
  it('shows the count line, in the kind’s own words, instead of going blank', () => {
    const target = render({ countRows: (count: number) => `${String(count)} servers, networking is off` })
    expect(target.querySelector('.summary-text')?.textContent).toContain('No selection, 5 servers, networking is off')
    expect(target.querySelector('.name')).toBeNull()
  })

  it('shows the files-and-dirs count on a kind without its own words', () => {
    const target = render({ volumeId: 'root', stats: stats({ totalFiles: 3, totalDirs: 2 }) })
    expect(target.querySelector('.summary-text')?.textContent).toMatch(/^No selection, 3 files/)
  })

  it('keeps the cursor-item line on a real item', () => {
    const target = render({ entry: dirEntry('testnas'), countRows: (count: number) => `${String(count)} servers` })
    expect(target.querySelector('.name')).not.toBeNull()
    expect(target.querySelector('.summary-text')).toBeNull()
  })

  it('keeps the cursor-item line on `..`, which is an item', () => {
    const target = render({ volumeId: 'root', entry: dirEntry('..') })
    expect(target.querySelector('.name')).not.toBeNull()
    expect(target.querySelector('.summary-text')).toBeNull()
  })
})
