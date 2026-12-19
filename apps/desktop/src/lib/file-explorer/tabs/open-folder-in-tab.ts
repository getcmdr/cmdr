/**
 * Opening a folder row in a new tab of its own pane: the right-click menu's "Open in new tab"
 * (the `nav.openInNewTab` command on the cursor row) and a middle click on the row, which opens
 * it in the background like a browser link.
 *
 * The new tab is a FRESH one at the folder (its own one-entry history), spliced in right after
 * the active tab, like the pinned-tab fork's. A tab mounts its listing when it becomes active
 * (`{#key activeTabId}`), so a background tab costs nothing until it's picked.
 */

import type { Location } from '#lib/tauri-commands/index.js'
import { addToastForPane } from '#lib/ui/toast/index.js'
import { tString } from '#lib/intl/messages.svelte.js'
import { createHistory } from '../navigation/navigation-history'
import { resolveLocationOrToast } from '../navigation/navigate-and-select'
import type { FileEntry } from '../types'
import { reportTabOpened } from './tab-analytics'
import { saveTabsForPane } from './tab-operations'
import { getActiveTab, getTabCount, MAX_TABS_PER_PANE, switchTab, type TabManager } from './tab-state-manager.svelte'
import type { TabState } from './tab-types'
import { copyColumnWidthsState } from '../views/full-list-column-widths'

type Pane = 'left' | 'right'

/**
 * Where a row's new tab lands, or `null` when the row has no tab to open: a file, a `..` whose
 * parent isn't known yet, or a row on the Servers list (`network`), which dials a server or
 * lands on another scheme rather than showing a folder. A search result's folder lives on
 * whatever volume holds it, so its location resolves first (the shared toast says so when its
 * drive is gone). A redirect row (a worktree's `.git`, a portal) opens where Enter would go.
 */
export async function folderTabLocation(
  entry: FileEntry,
  pane: { volumeId: string; isSearchResults: boolean },
): Promise<Location | null> {
  if (!entry.isDirectory || pane.volumeId === 'network') return null
  const path = entry.redirectToPath ?? entry.path
  if (!path) return null
  if (pane.isSearchResults) return resolveLocationOrToast(path)
  return { volumeId: pane.volumeId, path }
}

/** What a pane asks for when one of its folder rows opens in a new tab. */
export interface FolderTabRequest {
  location: Location
  /** Leave the active tab active (a middle click), else switch to the new tab. */
  background: boolean
  /** The row the cursor is on, remembered by the tab a foreground open leaves. */
  cursorFilename?: string | null
}

export interface OpenInNewTabRequest extends FolderTabRequest {
  pane: Pane
  getTabMgr: (pane: Pane) => TabManager
}

/** Opens `location` in a new tab of `pane`. At the tab limit it toasts, like ⌘T, and answers `false`. */
export function openLocationInNewTab(request: OpenInNewTabRequest): boolean {
  const { pane, location, getTabMgr, background } = request
  const mgr = getTabMgr(pane)
  if (getTabCount(mgr) >= MAX_TABS_PER_PANE) {
    reportTabOpened('folder', 'atCap', getTabCount(mgr))
    addToastForPane(pane, tString('commands.handler.tabLimitReached'), { level: 'warn' })
    return false
  }
  const activeTab = getActiveTab(mgr)
  const tab: TabState = {
    id: crypto.randomUUID(),
    path: location.path,
    volumeId: location.volumeId,
    history: createHistory(location.volumeId, location.path),
    sortBy: activeTab.sortBy,
    sortOrder: activeTab.sortOrder,
    viewMode: activeTab.viewMode,
    columnWidths: copyColumnWidthsState(activeTab.columnWidths),
    pinned: false,
    cursorFilename: null,
    unreachable: null,
  }
  mgr.tabs.splice(mgr.tabs.indexOf(activeTab) + 1, 0, tab)
  if (!background) switchTab(mgr, tab.id, request.cursorFilename ?? null)
  saveTabsForPane(pane, getTabMgr)
  reportTabOpened('folder', 'opened', getTabCount(mgr))
  return true
}
