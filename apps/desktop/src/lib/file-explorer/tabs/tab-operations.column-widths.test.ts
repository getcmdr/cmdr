/**
 * A tab's Full-view column widths (#804): every new tab inherits the active tab's
 * (as its own copy), they persist with the tab, and a tab saved before the field
 * existed comes back as auto.
 */
import { describe, it, expect, vi } from 'vitest'

vi.mock('#lib/app-status-store.js', () => ({ savePaneTabs: vi.fn(() => Promise.resolve()) }))
vi.mock('#lib/tauri-commands/index.js', () => ({
  showTabContextMenu: vi.fn(),
  onTabContextAction: vi.fn(() => Promise.resolve(() => {})),
  updatePinTabMenu: vi.fn(() => Promise.resolve()),
  trackEvent: vi.fn(() => Promise.resolve()),
}))
vi.mock('#lib/logging/logger.js', () => ({
  getAppLogger: () => ({ warn: vi.fn(), info: vi.fn(), error: vi.fn(), debug: vi.fn() }),
}))
vi.mock('#lib/ui/toast/index.js', () => ({ addToast: vi.fn(), addToastForPane: vi.fn() }))

import { buildPersistedPaneTabs, createInitialTabState, createTabManagerFromPersisted, newTab } from './tab-operations'
import { openLocationInNewTab } from './open-folder-in-tab'
import { createTabManager, getActiveTab, getAllTabs, type TabManager } from './tab-state-manager.svelte'
import type { PersistedTab } from './tab-types'
import type { ColumnWidthsState } from '../views/full-list-column-widths'

const manual: ColumnWidthsState = { mode: 'manual', widths: { name: 320, ext: 44, size: 72, date: 100 } }

function managerWithManualTab(): TabManager {
  const tab = createInitialTabState('/Users/test', 'root')
  tab.columnWidths = structuredClone(manual)
  return createTabManager(tab)
}

const identity = <T>(value: T): T => value

describe('a new tab', () => {
  it('starts in auto', () => {
    expect(createInitialTabState('/Users/test', 'root').columnWidths).toEqual({ mode: 'auto' })
  })

  it('inherits the active tab’s widths on ⌘T, as its own copy', () => {
    const mgr = managerWithManualTab()
    const active = getActiveTab(mgr)
    expect(newTab('left', () => mgr, identity)).toBe(true)
    const clone = getAllTabs(mgr).find((t) => t.id !== active.id)
    expect(clone?.columnWidths).toEqual(manual)
    expect(clone?.columnWidths).not.toBe(active.columnWidths)
  })

  it('inherits them when a folder opens in a new tab', () => {
    const mgr = managerWithManualTab()
    openLocationInNewTab({
      pane: 'left',
      location: { volumeId: 'root', path: '/Users/test/photos' },
      getTabMgr: () => mgr,
      background: false,
    })
    expect(getActiveTab(mgr).path).toBe('/Users/test/photos')
    expect(getActiveTab(mgr).columnWidths).toEqual(manual)
  })

  it('inherits auto too', () => {
    const mgr = createTabManager(createInitialTabState('/Users/test', 'root'))
    newTab('left', () => mgr, identity)
    expect(getAllTabs(mgr).every((t) => t.columnWidths.mode === 'auto')).toBe(true)
  })
})

describe('persistence', () => {
  it('saves and restores a manual layout', () => {
    const persisted = buildPersistedPaneTabs(managerWithManualTab())
    expect(persisted.tabs[0].columnWidths).toEqual(manual)
    const restored = createTabManagerFromPersisted(structuredClone(persisted))
    expect(getActiveTab(restored).columnWidths).toEqual(manual)
  })

  it('reads a tab saved before the field existed as auto', () => {
    const old: PersistedTab = {
      id: 'old-tab',
      path: '/Users/test',
      volumeId: 'root',
      sortBy: 'name',
      sortOrder: 'ascending',
      viewMode: 'full',
      pinned: false,
    }
    const restored = createTabManagerFromPersisted({ tabs: [old], activeTabId: 'old-tab' })
    expect(getActiveTab(restored).columnWidths).toEqual({ mode: 'auto' })
  })
})
