/**
 * Mirrors each pane's tab STRUCTURE (id / path / pinned / active / column-width mode / where Back and Forward lead) into the MCP
 * backend's tab store, debounced ~100 ms trailing. Lifted out of
 * `DualPaneExplorer` as a `*.svelte.ts` factory owning its own reactive `$effect`,
 * debounce timer, and cleanup.
 *
 * This is the MCP backend mirror (L8 / A5): the Rust state store for MCP, a
 * different target and debounce than disk persistence — NOT `app-status.json`
 * (that's `persistence-subscriber` / `tab-operations`). Sibling of
 * `pane-mcp-sync.svelte.ts`, which mirrors the live pane STATE; this one mirrors
 * the tab set.
 *
 * Created synchronously during component init (the `initListingDiffSync` /
 * `initPersistenceSubscriber` pattern) so the `$effect` gets Svelte's tracking
 * context. `syncTabsToBackend()` is also exposed for the one-shot initial push
 * `onMount` fires after persisted state loads; `cleanup()` clears the pending
 * timer from `onDestroy`.
 */

import { untrack } from 'svelte'
import { dependOn } from '#lib/utils/reactivity.js'
import { updatePaneTabs } from '#lib/tauri-commands/index.js'
import { getAllTabs, type TabManager } from '../../tabs/tab-state-manager.svelte'
import type { TabState } from '../../tabs/tab-types'
import { serializeVisibleColumns } from '../../views/full-list-column-model'
import { getEntryAt } from '../../navigation/navigation-history'
import type { TabHistory } from '#lib/ipc/bindings.js'

const TAB_SYNC_DEBOUNCE_MS = 100

export interface TabMcpSyncDeps {
  getLeftTabMgr: () => TabManager
  getRightTabMgr: () => TabManager
  /** Gates the effect so the load-from-disk tab creation doesn't push before init. */
  getInitialized: () => boolean
}

export interface TabMcpSync {
  /** Schedules a debounced push of both panes' tab sets to the MCP backend. Also
   *  called once from `onMount` for the initial sync after persisted state loads. */
  syncTabsToBackend: () => void
  /**
   * Pushes both panes' tab sets now and resolves once the backend has them, dropping any
   * pending debounced push. For a caller about to tell an agent the tabs changed (the MCP
   * `tab move` reply): the agent's next state read must not land inside the debounce.
   */
  syncTabsNow: () => Promise<void>
  /** Clears any pending debounce timer. Call from `onDestroy`. */
  cleanup: () => void
}

/**
 * Where Back and Forward would take the tab: what the backend judges before an agent working under a
 * grant moves the pane (`crates/cmdr-tools/src/granted.rs`), since only the window holds the history.
 */
function historyEnds(t: TabState): TabHistory {
  const at = t.history.currentIndex
  return { back: getEntryAt(t.history, at - 1)?.path ?? null, forward: getEntryAt(t.history, at + 1)?.path ?? null }
}

/** What the mirror shows of a tab, as one reactive read: a change in any of it pushes. */
function tabKey(t: TabState): string {
  const columns = serializeVisibleColumns(t.visibleColumns).join(',')
  const { back, forward } = historyEnds(t)
  return `${t.id}:${t.pinned ? 'p' : ''}:${t.columnWidths.mode}:${columns}:${t.columnOrder.join(',')}:${t.path}:${back ?? ''}:${forward ?? ''}`
}

export function initTabMcpSync(deps: TabMcpSyncDeps): TabMcpSync {
  let tabSyncTimer: ReturnType<typeof setTimeout> | null = null

  function tabsOf(mgr: TabManager) {
    return getAllTabs(mgr).map((t) => ({
      id: t.id,
      path: t.path,
      pinned: t.pinned,
      active: t.id === mgr.activeTabId,
      manualColumnWidths: t.columnWidths.mode === 'manual',
      visibleColumns: serializeVisibleColumns(t.visibleColumns),
      columnOrder: [...t.columnOrder],
      history: historyEnds(t),
    }))
  }

  async function pushTabs(): Promise<void> {
    await Promise.all([
      updatePaneTabs('left', tabsOf(deps.getLeftTabMgr())),
      updatePaneTabs('right', tabsOf(deps.getRightTabMgr())),
    ])
  }

  function clearTimer(): void {
    if (tabSyncTimer) clearTimeout(tabSyncTimer)
    tabSyncTimer = null
  }

  function syncTabsToBackend(): void {
    clearTimer()
    tabSyncTimer = setTimeout(() => {
      tabSyncTimer = null
      void pushTabs()
    }, TAB_SYNC_DEBOUNCE_MS)
  }

  async function syncTabsNow(): Promise<void> {
    clearTimer()
    await pushTabs()
  }

  // Reactive effect: sync tab structural changes to the MCP backend
  $effect(() => {
    const leftTabMgr = deps.getLeftTabMgr()
    const rightTabMgr = deps.getRightTabMgr()
    // Read reactive values to establish Svelte reactivity dependencies.
    // Include path so MCP state updates when the active tab navigates.
    dependOn(
      getAllTabs(leftTabMgr).map(tabKey),
      getAllTabs(rightTabMgr).map(tabKey),
      leftTabMgr.activeTabId,
      rightTabMgr.activeTabId,
    )

    if (!deps.getInitialized()) return

    untrack(() => {
      syncTabsToBackend()
    })
  })

  return {
    syncTabsToBackend,
    syncTabsNow,
    cleanup: clearTimer,
  }
}
