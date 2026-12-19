import type { NavigationHistory } from '../navigation/navigation-history'
import type { SortColumn, SortOrder } from '../types'
import type { ViewMode } from '#lib/app-status-store.js'
import type { Location } from '#lib/tauri-commands/index.js'
import type { ColumnWidthsState } from '../views/full-list-column-widths'

export type TabId = string // crypto.randomUUID()

/** Tracks a tab whose volume couldn't be resolved at startup (timeout or unreachable path). */
export interface UnreachableState {
  /** The original path the tab was trying to restore */
  originalPath: string
  /** Whether a retry is currently in progress */
  retrying: boolean
}

/** Full runtime state for one tab. Composes `Location` (the tab's volumeId + path). */
export interface TabState extends Location {
  id: TabId
  history: NavigationHistory
  sortBy: SortColumn
  sortOrder: SortOrder
  viewMode: ViewMode
  /**
   * Full view's column widths, auto or the user's manual tracks (stored at text scale 1).
   * A new tab inherits the active tab's (`copyColumnWidthsState`). `views/full-list-column-widths.ts`.
   */
  columnWidths: ColumnWidthsState
  pinned: boolean
  /** Saved on switch-away, restored on switch-to */
  cursorFilename: string | null
  /** Set when the tab's volume resolution timed out at startup */
  unreachable: UnreachableState | null
  /**
   * The row (by its path) the tab's next listing of `path` puts its cursor on, once: a
   * restored share-list tab's server row on the Servers list, or the row `..` out of a
   * server's top folder came from. Never persisted. `pane/navigate/restored-landing.svelte.ts`.
   */
  landOn?: { path: string; selectPath: string }
}

/**
 * Stored in app-status.json per tab. Composes `Location`, which keeps the
 * `volumeId` + `path` field names byte-identical so persisted tabs round-trip.
 */
export interface PersistedTab extends Location {
  id: TabId
  sortBy: SortColumn
  sortOrder: SortOrder
  viewMode: ViewMode
  /** Absent in tabs saved before #804, read back as auto (`parseColumnWidthsState`). */
  columnWidths?: ColumnWidthsState
  pinned: boolean
}

/** Stored in app-status.json per pane side */
export interface PersistedPaneTabs {
  tabs: PersistedTab[]
  activeTabId: TabId
}
