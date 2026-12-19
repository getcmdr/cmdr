/**
 * Keeps View > Auto set column widths' check on the focused pane's active tab (#804).
 *
 * ONE `$effect` reads the focused tab's column-widths mode and pushes it on change,
 * deduped, so focus, tab switch, pane swap, and every path that flips it (a border
 * drag, the command, the header popup, a menu pick) reach the menu through this one
 * derivation. Whether the row is enabled is the focused-pane gate's
 * (`volume/focused-pane-availability.svelte.ts`, which reads `autoColumnWidthsOf`).
 *
 * Main window only: it's the only window with panes. A language rebuild of the bar
 * needs no re-push: Rust re-applies what it was last told.
 */

import { updateAutoColumnWidthsMenu } from '#lib/tauri-commands/index.js'
import { getAppLogger } from '#lib/logging/logger.js'
import { isSnapshotPath } from '../navigation/real-folder-history'
import { getActiveTab } from '../tabs/tab-state-manager.svelte'
import type { TabState } from '../tabs/tab-types'
import { explorerState } from './explorer-state.svelte'

const log = getAppLogger('fileExplorer')

/**
 * A tab's "Auto set column widths" state where its widths are the user's to set (Full
 * view of a file pane), else `null` (Brief view, a search-results pane). The header
 * popup, the View menu, and the command all read this one answer.
 */
export function autoColumnWidthsOf(tab: Pick<TabState, 'viewMode' | 'path' | 'columnWidths'>): boolean | null {
  if (tab.viewMode !== 'full' || isSnapshotPath(tab.path)) return null
  return tab.columnWidths.mode === 'auto'
}

/** The focused pane's state (`autoColumnWidthsOf`). Reactive. */
export function focusedPaneAutoColumnWidths(): boolean | null {
  return autoColumnWidthsOf(getActiveTab(explorerState.getTabMgr(explorerState.getFocusedPane())))
}

let stopSync: (() => void) | null = null

/**
 * Starts pushing the focused tab's state to View > Auto set column widths, and returns
 * the stop function. Idempotent (HMR re-runs main-window startup). Outside Full view the
 * row greys and keeps showing the tab's last state.
 */
export function startColumnWidthsMenuSync(): () => void {
  if (stopSync) return stopSync

  const dispose = $effect.root(() => {
    let lastSent: boolean | null = null
    $effect(() => {
      const tab = getActiveTab(explorerState.getTabMgr(explorerState.getFocusedPane()))
      const checked = tab.columnWidths.mode === 'auto'
      if (checked === lastSent) return
      lastSent = checked
      void updateAutoColumnWidthsMenu(checked).catch((err: unknown) => {
        // The check stays where it was; the toggle itself still works.
        log.warn("Couldn't update View > Auto set column widths' check: {error}", { error: err })
      })
    })
  })

  stopSync = () => {
    dispose()
    stopSync = null
  }
  return stopSync
}
