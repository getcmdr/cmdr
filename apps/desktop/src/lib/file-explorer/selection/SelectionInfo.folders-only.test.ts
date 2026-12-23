/**
 * The footer over a folders-only selection. Svelte trims the space at the start of an
 * `{#if}` block, which ran the words together: "1 of 3 dirsselected."
 */

import { describe, it, expect, vi } from 'vitest'
import { mount } from 'svelte'
import type { ListingStats } from '../types'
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

describe('SelectionInfo with only folders selected', () => {
  it('keeps the words apart when the folders have no known size', () => {
    const stats: ListingStats = {
      totalFiles: 0,
      totalDirs: 3,
      totalSize: 0,
      totalPhysicalSize: 0,
      totalSmartSize: 0,
      selectedFiles: 0,
      selectedDirs: 1,
      selectedSize: 0,
      selectedPhysicalSize: 0,
      selectedSmartSize: 0,
    }
    const target = document.createElement('div')
    document.body.appendChild(target)
    mount(SelectionInfo, {
      target,
      props: {
        viewMode: 'full',
        volumeId: 'root',
        entry: null,
        stats,
        selectedCount: 1,
        effectiveSortBy: 'name',
        showVolumeSpace: false,
      },
    })
    const text = target.querySelector('.summary-text')?.textContent.replace(/\s+/g, ' ').trim()
    expect(text).toBe('1 of 3 dirs selected.')
  })
})
