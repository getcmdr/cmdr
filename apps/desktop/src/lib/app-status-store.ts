// App status persistence for paths and focus state

import { load } from '@tauri-apps/plugin-store'
import type { Store } from '@tauri-apps/plugin-store'
import type { SortColumn } from './file-explorer/types'
import { defaultSortOrders } from './file-explorer/types'
import type { PersistedTab, PersistedPaneTabs } from './file-explorer/tabs/tab-types'
import { resolveValidPath } from './file-explorer/navigation/path-resolution'
import { isSnapshotPath } from './file-explorer/navigation/real-folder-history'
import { volumeScheme } from './volume-scheme'
import { resolveStorePath } from './settings/store-path'
import type { Location } from './tauri-commands'
import type { RestoredTabPath } from '#lib/ipc/bindings.js'
import { isShareListLocation } from './servers/share-list-path'
import { parseColumnWidthsState } from './file-explorer/views/full-list-column-widths'

/** The Servers list's path on the `network` volume, where a restored share-list tab lands. */
const SERVERS_LIST_PATH = 'smb://'

const STORE_NAME = 'app-status.json'
const DEFAULT_PATH = '~'
const DEFAULT_VOLUME_ID = 'root'
const DEFAULT_SORT_BY: SortColumn = 'name'

export type ViewMode = 'full' | 'brief'

export interface AppStatus {
  leftPath: string
  rightPath: string
  focusedPane: 'left' | 'right'
  leftViewMode: ViewMode
  rightViewMode: ViewMode
  leftVolumeId: string
  rightVolumeId: string
  leftSortBy: SortColumn
  rightSortBy: SortColumn
  /** Left pane width as percentage (25-75). Default: 50 */
  leftPaneWidthPercent: number
  /** Whether the Ask Cmdr rail is open. Default: false */
  askCmdrRailOpen: boolean
  /** Ask Cmdr rail width in px (280-520). Default: 340 */
  askCmdrRailWidth: number
  /**
   * Whether this install has already had its one-shot first-run pane layout decided.
   * Set once and never cleared. See `file-explorer/pane/layout/first-run-layout.ts`.
   */
  firstRunLayoutApplied: boolean
}

const DEFAULT_LEFT_PANE_WIDTH_PERCENT = 50
const DEFAULT_ASK_CMDR_RAIL_WIDTH = 340
const ASK_CMDR_RAIL_MIN_WIDTH = 280
const ASK_CMDR_RAIL_MAX_WIDTH = 520

const DEFAULT_STATUS: AppStatus = {
  leftPath: DEFAULT_PATH,
  rightPath: DEFAULT_PATH,
  focusedPane: 'left',
  leftViewMode: 'brief',
  rightViewMode: 'brief',
  leftVolumeId: DEFAULT_VOLUME_ID,
  rightVolumeId: DEFAULT_VOLUME_ID,
  leftSortBy: DEFAULT_SORT_BY,
  rightSortBy: DEFAULT_SORT_BY,
  leftPaneWidthPercent: DEFAULT_LEFT_PANE_WIDTH_PERCENT,
  askCmdrRailOpen: false,
  askCmdrRailWidth: DEFAULT_ASK_CMDR_RAIL_WIDTH,
  firstRunLayoutApplied: false,
}

let storeInstance: Store | null = null

async function getStore(): Promise<Store> {
  if (!storeInstance) {
    // Resolve the store path so isolated instances (dev, per-worktree dev, E2E)
    // don't read the real production `app-status.json`. See `settings/store-path.ts`.
    const storePath = await resolveStorePath(STORE_NAME)
    storeInstance = await load(storePath)
  }
  return storeInstance
}

/**
 * Resolves a persisted path, falling back to ~ if nothing exists.
 * Uses resolveValidPath with no timeout (startup paths are local, no hung-mount risk at load time)
 * and the caller's pathExistsFn (which may be mocked in tests).
 *
 * ❗ **A `<scheme>://` path is returned as it stands, unprobed.** It belongs to a
 * volume with no local mount (a server, a phone), so `pathExists` is false for
 * every one of them at launch and probing can only ever shorten a path that was
 * right. Launch must NOT dial a server to find out either: four servers waking a
 * Mac would be four Keychain reads and four network waits nobody asked for
 * (`file-explorer/navigation/DETAILS.md` § "Restoring a remote path"). The tab
 * comes back on its subpath
 * and dials when the user activates it. The `volumeId === 'network'` exemptions
 * at this function's four call sites are the same idea, one volume at a time;
 * this rule is PATH-shaped, so it covers the volumes that don't have a fixed id.
 */
export async function resolvePersistedPath(
  path: string,
  pathExistsFn: (p: string) => Promise<boolean>,
): Promise<string> {
  // ❗ The second slash is optional: a one-slash `sftp:/srv/data` is not a shape
  // the app writes, but a `://` test misses it and the walk below then chops it
  // to `/` and answers `~` on the boot disk. Same guard as `schemeRootOf`.
  if (/^[a-z][a-z\d+.-]*:\/\/?/i.test(path)) return path
  return (await resolveValidPath(path, { pathExistsFn, timeoutMs: 0 })) ?? DEFAULT_PATH
}

/**
 * A stored tab's path, made safe to land on.
 *
 * ❗ **A tab on an SMB share comes back unprobed**, like a `<scheme>://` path: an
 * unmounted share has no folder on disk, so a walk here would shorten a path that was
 * right to `/Volumes` before anything could tell whether the share is a saved place.
 * `file-explorer/pane/initialization.ts::restoreShareTab` decides, with the saved
 * list in hand, and walks it with [`resolvePersistedPath`] when it isn't one.
 */
/**
 * Where a stored tab opens: as stored, on its volume's live root, or `notReady` while the
 * startup sweep hasn't registered its volume. Production passes `liveVolumePath`
 * (`#lib/tauri-commands`); the rule is the backend's `location/last_roots.rs`.
 */
export type LivePathFn = (args: { volumeId: string; path: string }) => Promise<RestoredTabPath>

const noLivePath: LivePathFn = () => Promise.resolve({ kind: 'keep' })

/** A pane's loaded tabs, plus the ones whose volume the startup sweep hadn't registered yet. */
export interface LoadedPaneTabs extends PersistedPaneTabs {
  /**
   * Tabs kept exactly as stored (path and volume id, unprobed) because nothing could tell
   * where their volume is yet. ❌ Never re-key one from an incomplete registry.
   */
  registryPendingTabIds: string[]
  /**
   * Tabs that were on a server's share list, restored as the Servers list: the share-list
   * path each one's Servers list lands its cursor on (`restoreShareListLocation`). Absent when none.
   */
  landOnServerByTabId?: Record<string, string>
}

/**
 * A stored tab, its path rebased when its volume's root moved since the tab was saved (a drive
 * back on another letter), BEFORE the existence walk: walking first would probe the old root,
 * which may now be another disk. ❌ Never let the path follow the letter instead of the disk.
 */
async function followMovedRoot(
  location: Location,
  livePathFn: LivePathFn,
): Promise<{ location: Location; pending: boolean }> {
  const live = await livePathFn({ volumeId: location.volumeId, path: location.path })
  if (live.kind === 'moved') return { location: { ...location, path: live.path }, pending: false }
  return { location, pending: live.kind === 'notReady' }
}

/** A restored tab's location, plus the server its Servers list lands on when it was a share list. */
interface RestoredLocation {
  location: Location
  pending: boolean
  landOnServer?: string
}

/**
 * A stored location on a server's share list comes back as the Servers list, with the
 * share-list path kept as where the cursor lands. ❗ Never the share list itself:
 * that would list the server at launch, which nobody asked for (#324, and a possible
 * Keychain read). `null` for any other location.
 */
export function restoreShareListLocation(location: Location): { location: Location; landOnServer: string } | null {
  if (!isShareListLocation(location.volumeId, location.path)) return null
  return { location: { volumeId: 'network', path: SERVERS_LIST_PATH }, landOnServer: location.path }
}

/** A stored tab's location, restored: share list to the Servers list, snapshot swapped, root followed, then walked. */
async function restoreTabLocation(
  location: Location,
  pathExistsFn: (p: string) => Promise<boolean>,
  livePathFn: LivePathFn,
): Promise<RestoredLocation> {
  // FIRST, so nothing below (`live_volume_path`, the existence walk) is ever asked about a server.
  const shareList = restoreShareListLocation(location)
  if (shareList) return { location: shareList.location, pending: false, landOnServer: shareList.landOnServer }
  // A stored snapshot path can't come back; it's swapped for a real folder first.
  const followed = await followMovedRoot(await restoreSnapshotLocation(location.path, location.volumeId), livePathFn)
  // Pending: keep the stored path unprobed. Walking it would probe the old root, which may
  // be another disk now.
  if (followed.pending) return followed
  return {
    location: { ...followed.location, path: await resolveTabPath(followed.location, pathExistsFn) },
    pending: false,
  }
}

async function resolveTabPath(location: Location, pathExistsFn: (p: string) => Promise<boolean>): Promise<string> {
  if (location.volumeId === 'network' || volumeScheme(location.volumeId) === 'smb') return location.path
  return await resolvePersistedPath(location.path, pathExistsFn)
}

/**
 * A stored location, with a `search-results://` snapshot swapped for somewhere real.
 *
 * A snapshot id names an in-memory, per-session result set, so one that reaches disk
 * names nothing by the time it's read back: the pane came up on a path that isn't a
 * folder and the app flickered instead of listing anything. `tab-operations.ts` keeps
 * snapshots out of new writes; this is what rescues the installs that already stored one,
 * and the tabs whose history held no real folder to write instead.
 *
 * The default volume's last-used folder is where the pane lands, which is the same
 * fallback ladder an unresolvable path gets, ending at `~`.
 */
async function restoreSnapshotLocation(path: string, volumeId: string): Promise<Location> {
  if (!isSnapshotPath(path)) return { path, volumeId }
  const lastUsed = await getLastUsedPathForVolume(DEFAULT_VOLUME_ID)
  return { path: lastUsed ?? DEFAULT_PATH, volumeId: DEFAULT_VOLUME_ID }
}

function parseViewMode(raw: unknown): ViewMode {
  return raw === 'full' || raw === 'brief' ? raw : 'full'
}

function parseSortColumn(raw: unknown): SortColumn {
  const validColumns: SortColumn[] = ['name', 'extension', 'size', 'modified', 'created', 'added']
  if (typeof raw === 'string' && validColumns.includes(raw as SortColumn)) {
    return raw as SortColumn
  }
  return DEFAULT_SORT_BY
}

function parsePaneWidthPercent(raw: unknown): number {
  if (typeof raw === 'number' && raw >= 25 && raw <= 75) {
    return raw
  }
  return DEFAULT_LEFT_PANE_WIDTH_PERCENT
}

function parseRailWidth(raw: unknown): number {
  if (typeof raw === 'number' && raw >= ASK_CMDR_RAIL_MIN_WIDTH && raw <= ASK_CMDR_RAIL_MAX_WIDTH) {
    return raw
  }
  return DEFAULT_ASK_CMDR_RAIL_WIDTH
}

export async function loadAppStatus(pathExists: (p: string) => Promise<boolean>): Promise<AppStatus> {
  try {
    const store = await getStore()
    const leftPath = ((await store.get('leftPath')) as string) || DEFAULT_PATH
    const rightPath = ((await store.get('rightPath')) as string) || DEFAULT_PATH
    const rawFocusedPane = await store.get('focusedPane')
    const focusedPane: 'left' | 'right' = rawFocusedPane === 'right' ? 'right' : 'left'
    const leftViewMode = parseViewMode(await store.get('leftViewMode'))
    const rightViewMode = parseViewMode(await store.get('rightViewMode'))
    const leftVolumeId = ((await store.get('leftVolumeId')) as string) || DEFAULT_VOLUME_ID
    const rightVolumeId = ((await store.get('rightVolumeId')) as string) || DEFAULT_VOLUME_ID
    const leftSortBy = parseSortColumn(await store.get('leftSortBy'))
    const rightSortBy = parseSortColumn(await store.get('rightSortBy'))
    const leftPaneWidthPercent = parsePaneWidthPercent(await store.get('leftPaneWidthPercent'))
    const askCmdrRailOpen = (await store.get('askCmdrRailOpen')) === true
    const askCmdrRailWidth = parseRailWidth(await store.get('askCmdrRailWidth'))
    const firstRunLayoutApplied = (await store.get('firstRunLayoutApplied')) === true

    // A stored snapshot path can't come back; it's swapped for a real folder first. A share
    // list comes back as the Servers list, as a tab does (these keys feed no pane: symmetry only).
    const asStored = (path: string, volumeId: string): Location =>
      restoreShareListLocation({ volumeId, path })?.location ?? { volumeId, path }
    const leftStored = asStored(leftPath, leftVolumeId)
    const rightStored = asStored(rightPath, rightVolumeId)
    const left = await restoreSnapshotLocation(leftStored.path, leftStored.volumeId)
    const right = await restoreSnapshotLocation(rightStored.path, rightStored.volumeId)

    // Resolve paths with fallback - skip for virtual 'network' volume
    const resolvedLeftPath = left.volumeId === 'network' ? left.path : await resolvePersistedPath(left.path, pathExists)
    const resolvedRightPath =
      right.volumeId === 'network' ? right.path : await resolvePersistedPath(right.path, pathExists)

    return {
      leftPath: resolvedLeftPath,
      rightPath: resolvedRightPath,
      focusedPane,
      leftViewMode,
      rightViewMode,
      leftVolumeId: left.volumeId,
      rightVolumeId: right.volumeId,
      leftSortBy,
      rightSortBy,
      leftPaneWidthPercent,
      askCmdrRailOpen,
      askCmdrRailWidth,
      firstRunLayoutApplied,
    }
  } catch {
    // If store fails, return defaults
    return DEFAULT_STATUS
  }
}

const SAVE_DEBOUNCE_MS = 200
let saveDebounceTimer: ReturnType<typeof setTimeout> | null = null
let pendingSave: Partial<AppStatus> | null = null

/** Debounced save: merges with pending writes and flushes after 200ms of inactivity. */
export function saveAppStatus(status: Partial<AppStatus>): void {
  pendingSave = { ...pendingSave, ...status }

  if (saveDebounceTimer !== null) {
    clearTimeout(saveDebounceTimer)
  }

  saveDebounceTimer = setTimeout(() => {
    const toSave = pendingSave
    pendingSave = null
    saveDebounceTimer = null
    if (toSave) {
      void doSaveAppStatus(toSave)
    }
  }, SAVE_DEBOUNCE_MS)
}

async function doSaveAppStatus(status: Partial<AppStatus>): Promise<void> {
  try {
    const store = await getStore()
    if (status.leftPath !== undefined) {
      await store.set('leftPath', status.leftPath)
    }
    if (status.rightPath !== undefined) {
      await store.set('rightPath', status.rightPath)
    }
    if (status.focusedPane !== undefined) {
      await store.set('focusedPane', status.focusedPane)
    }
    if (status.leftViewMode !== undefined) {
      await store.set('leftViewMode', status.leftViewMode)
    }
    if (status.rightViewMode !== undefined) {
      await store.set('rightViewMode', status.rightViewMode)
    }
    if (status.leftVolumeId !== undefined) {
      await store.set('leftVolumeId', status.leftVolumeId)
    }
    if (status.rightVolumeId !== undefined) {
      await store.set('rightVolumeId', status.rightVolumeId)
    }
    if (status.leftSortBy !== undefined) {
      await store.set('leftSortBy', status.leftSortBy)
    }
    if (status.rightSortBy !== undefined) {
      await store.set('rightSortBy', status.rightSortBy)
    }
    if (status.leftPaneWidthPercent !== undefined) {
      await store.set('leftPaneWidthPercent', status.leftPaneWidthPercent)
    }
    if (status.askCmdrRailOpen !== undefined) {
      await store.set('askCmdrRailOpen', status.askCmdrRailOpen)
    }
    if (status.askCmdrRailWidth !== undefined) {
      await store.set('askCmdrRailWidth', status.askCmdrRailWidth)
    }
    if (status.firstRunLayoutApplied !== undefined) {
      await store.set('firstRunLayoutApplied', status.firstRunLayoutApplied)
    }
    await store.save()
  } catch {
    // Silently fail - persistence is nice-to-have
  }
}

/**
 * Writes immediately instead of after the 200 ms debounce, and resolves once the file is
 * on disk. For state whose loss would change behavior on the next launch rather than just
 * lose a nicety: the first-run layout marker is written during startup, which is followed
 * by plenty of things that can quit the app.
 */
export async function saveAppStatusNow(status: Partial<AppStatus>): Promise<void> {
  await doSaveAppStatus(status)
}

/**
 * Keys whose presence proves a pane was navigated in some earlier run. Both SIDES are
 * listed because nav-state persists per pane (`persistence-subscriber.svelte.ts` runs one
 * effect per side), so someone who only ever moved their right pane has no left keys at
 * all. The `*Tabs` keys are what a current install writes; the scalar `*Path` keys are the
 * pre-tabs shape a long-untouched install may still be the only carrier of.
 */
const PANE_STATE_KEYS = ['leftTabs', 'rightTabs', 'leftPath', 'rightPath'] as const

/**
 * Whether `app-status.json` already carries pane state, meaning this install has run
 * before. KEY PRESENCE is the signal, never tab content: a user who left an empty tab
 * list still has a layout of their own.
 *
 * Reads the store directly rather than going through `loadAppStatus`, which fills in
 * defaults and so can't tell "saved the home folder" from "never saved anything".
 * An unreadable store answers `true`: assuming a prior install only skips a nicety,
 * while assuming a fresh one would overwrite somebody's real layout.
 */
export async function hasPersistedPaneState(): Promise<boolean> {
  try {
    const store = await getStore()
    for (const key of PANE_STATE_KEYS) {
      if (await store.has(key)) return true
    }
    return false
  } catch {
    return true
  }
}

/** Map of volumeId -> last used path for that volume */
export type VolumePathMap = Record<string, string>

function isValidPathMap(value: unknown): value is VolumePathMap {
  if (typeof value !== 'object' || value === null) return false
  return Object.entries(value).every(([k, v]) => typeof k === 'string' && typeof v === 'string')
}

/**
 * Gets the last used path for a specific volume.
 * Returns undefined if no path is stored.
 */
export async function getLastUsedPathForVolume(volumeId: string): Promise<string | undefined> {
  try {
    const store = await getStore()
    const lastUsedPaths = await store.get('lastUsedPaths')
    if (isValidPathMap(lastUsedPaths)) {
      return lastUsedPaths[volumeId]
    }
    return undefined
  } catch {
    return undefined
  }
}

/**
 * Saves the last used path for a specific volume.
 * This is more efficient than loading/saving the full status.
 */
export async function saveLastUsedPathForVolume(volumeId: string, path: string): Promise<void> {
  try {
    const store = await getStore()
    const lastUsedPaths = await store.get('lastUsedPaths')
    const paths: VolumePathMap = isValidPathMap(lastUsedPaths) ? lastUsedPaths : {}
    paths[volumeId] = path
    await store.set('lastUsedPaths', paths)
    await store.save()
  } catch {
    // Silently fail - persistence is nice-to-have
  }
}

/**
 * Forgets the last used path for a volume id nothing will carry again: a saved
 * server that moved to a new address took its path along under its new id.
 */
export async function forgetLastUsedPathForVolume(volumeId: string): Promise<void> {
  try {
    const store = await getStore()
    const lastUsedPaths = await store.get('lastUsedPaths')
    if (!isValidPathMap(lastUsedPaths) || !(volumeId in lastUsedPaths)) return
    const paths: VolumePathMap = Object.fromEntries(Object.entries(lastUsedPaths).filter(([id]) => id !== volumeId))
    await store.set('lastUsedPaths', paths)
    await store.save()
  } catch {
    // Silently fail - persistence is nice-to-have
  }
}

// ============================================================================
// Command palette recents persistence
// ============================================================================

export const RECENT_COMMANDS_LIMIT = 10

/**
 * Pure update step for the recents list: move `commandId` to the front,
 * drop any prior occurrence, cap at RECENT_COMMANDS_LIMIT. Exposed for testing.
 */
export function dedupAndPrependRecent(existing: string[], commandId: string): string[] {
  return [commandId, ...existing.filter((id) => id !== commandId)].slice(0, RECENT_COMMANDS_LIMIT)
}

/**
 * Loads the list of recently executed command IDs, most-recent first.
 * Returns an empty array if nothing was saved or parsing fails.
 */
export async function loadRecentCommands(): Promise<string[]> {
  try {
    const store = await getStore()
    const raw = await store.get('recentCommandIds')
    if (!Array.isArray(raw)) return []
    return raw.filter((id): id is string => typeof id === 'string').slice(0, RECENT_COMMANDS_LIMIT)
  } catch {
    return []
  }
}

/**
 * Records a command execution. The given ID is moved to the front; if it was
 * already in the list, the previous entry is dropped (no duplicates). The list
 * is capped at RECENT_COMMANDS_LIMIT entries.
 */
export async function pushRecentCommand(commandId: string): Promise<void> {
  try {
    const store = await getStore()
    const existing = await loadRecentCommands()
    const next = dedupAndPrependRecent(existing, commandId)
    await store.set('recentCommandIds', next)
    await store.save()
  } catch {
    // Silently fail - persistence is nice-to-have
  }
}

/**
 * Loads recents and drops any IDs that aren't in `validIds`. If anything was
 * pruned, the cleaned list is written back. Returns the (possibly pruned) list.
 *
 * Call this on palette open: it self-heals the store against commands that were
 * renamed or removed since the user last used them. Without it, stale IDs would
 * just take up slots in the cap-10 list and reduce the visible recents count.
 */
export async function pruneRecentCommands(validIds: ReadonlySet<string>): Promise<string[]> {
  try {
    const existing = await loadRecentCommands()
    const pruned = existing.filter((id) => validIds.has(id))
    if (pruned.length !== existing.length) {
      const store = await getStore()
      await store.set('recentCommandIds', pruned)
      await store.save()
    }
    return pruned
  } catch {
    return []
  }
}

// ============================================================================
// Settings window section persistence
// ============================================================================

const DEFAULT_SETTINGS_SECTION = ['Appearance', 'Colors and formats']

/**
 * Loads the last viewed settings section.
 * Returns default section if not previously saved.
 */
export async function loadLastSettingsSection(): Promise<string[]> {
  try {
    const store = await getStore()
    const section = await store.get('lastSettingsSection')
    if (Array.isArray(section) && section.every((s): s is string => typeof s === 'string')) {
      return section
    }
    return DEFAULT_SETTINGS_SECTION
  } catch {
    return DEFAULT_SETTINGS_SECTION
  }
}

/**
 * Saves the current settings section for next time.
 */
export async function saveLastSettingsSection(section: string[]): Promise<void> {
  try {
    const store = await getStore()
    await store.set('lastSettingsSection', section)
    await store.save()
  } catch {
    // Silently fail
  }
}

// ============================================================================
// Progress dialog height persistence
// ============================================================================

const PROGRESS_DIALOG_HEIGHT_KEY = 'progressDialogHeight'

/**
 * The height, in px, the user last dragged the progress dialog to while its
 * transfer tree showed, or `null` before they ever did. The dialog fits it to
 * the window it opens in (`ModalDialog`'s `restoreHeight`).
 */
export async function loadProgressDialogHeight(): Promise<number | null> {
  try {
    const store = await getStore()
    const height = await store.get(PROGRESS_DIALOG_HEIGHT_KEY)
    return typeof height === 'number' && Number.isFinite(height) && height > 0 ? height : null
  } catch {
    return null
  }
}

/** Remembers the height a resize drag of the progress dialog ended at. */
export async function saveProgressDialogHeight(height: number): Promise<void> {
  try {
    const store = await getStore()
    await store.set(PROGRESS_DIALOG_HEIGHT_KEY, Math.round(height))
    await store.save()
  } catch {
    // Silently fail - persistence is nice-to-have
  }
}

// ============================================================================
// AI suggestions dialog place
// ============================================================================

const SUGGESTED_OPS_PLACE_KEY = 'suggestedOpsPlace'

/** One group's place in the AI suggestions dialog: the cursor row, by path with its index as the hint, and the scroll. */
export interface SuggestedOpsGroupPlace {
  path: string
  index: number
  scrollTop: number
}

/**
 * Where the AI suggestions dialog was (#1929), so reopening it, after a reveal or a restart,
 * lands on the same row. Keyed by group id (as a string: JSON keys), and pruned to the groups
 * still waiting each time the dialog saves.
 */
export interface SuggestedOpsPlace {
  activeGroupId: number | null
  groups: Record<string, SuggestedOpsGroupPlace>
}

function isGroupPlace(raw: unknown): raw is SuggestedOpsGroupPlace {
  if (typeof raw !== 'object' || raw === null) return false
  const obj = raw as Record<string, unknown>
  return (
    typeof obj.path === 'string' &&
    typeof obj.index === 'number' &&
    Number.isInteger(obj.index) &&
    obj.index >= 0 &&
    typeof obj.scrollTop === 'number' &&
    Number.isFinite(obj.scrollTop) &&
    obj.scrollTop >= 0
  )
}

/** The dialog's remembered place; empty before it was ever used, and for anything malformed. */
export async function loadSuggestedOpsPlace(): Promise<SuggestedOpsPlace> {
  const empty: SuggestedOpsPlace = { activeGroupId: null, groups: {} }
  try {
    const store = await getStore()
    const raw = await store.get(SUGGESTED_OPS_PLACE_KEY)
    if (typeof raw !== 'object' || raw === null) return empty
    const obj = raw as Record<string, unknown>
    const groups: Record<string, SuggestedOpsGroupPlace> = {}
    if (typeof obj.groups === 'object' && obj.groups !== null) {
      for (const [id, place] of Object.entries(obj.groups)) if (isGroupPlace(place)) groups[id] = place
    }
    const activeGroupId = typeof obj.activeGroupId === 'number' ? obj.activeGroupId : null
    return { activeGroupId, groups }
  } catch {
    return empty
  }
}

/** Remembers the dialog's place. The caller debounces: it saves as the cursor moves and the lists scroll. */
export async function saveSuggestedOpsPlace(place: SuggestedOpsPlace): Promise<void> {
  try {
    const store = await getStore()
    await store.set(SUGGESTED_OPS_PLACE_KEY, place)
    await store.save()
  } catch {
    // Silently fail - persistence is nice-to-have
  }
}

// ============================================================================
// Tab persistence
// ============================================================================

function isValidPersistedTab(raw: unknown): raw is PersistedTab {
  if (typeof raw !== 'object' || raw === null) return false
  const obj = raw as Record<string, unknown>
  return (
    typeof obj.id === 'string' &&
    typeof obj.path === 'string' &&
    typeof obj.volumeId === 'string' &&
    parseSortColumn(obj.sortBy) === obj.sortBy &&
    (obj.sortOrder === 'ascending' || obj.sortOrder === 'descending') &&
    (obj.viewMode === 'full' || obj.viewMode === 'brief') &&
    typeof obj.pinned === 'boolean'
  )
}

function isValidPersistedPaneTabs(raw: unknown): raw is PersistedPaneTabs {
  if (typeof raw !== 'object' || raw === null) return false
  const obj = raw as Record<string, unknown>
  if (!Array.isArray(obj.tabs) || typeof obj.activeTabId !== 'string') return false
  return obj.tabs.length > 0 && obj.tabs.every(isValidPersistedTab)
}

/** The restored tabs' Servers-list landings, by tab id. */
function landingsByTabId(restored: { tab: PersistedTab; landOnServer?: string }[]): Record<string, string> {
  const byId: Record<string, string> = {}
  for (const { tab, landOnServer } of restored) if (landOnServer !== undefined) byId[tab.id] = landOnServer
  return byId
}

/**
 * Loads persisted tab state for a pane side.
 * Falls back to migration from old scalar keys if no tab data exists.
 */
export async function loadPaneTabs(
  side: 'left' | 'right',
  pathExistsFn: (p: string) => Promise<boolean>,
  livePathFn: LivePathFn = noLivePath,
): Promise<LoadedPaneTabs> {
  try {
    const store = await getStore()
    const key = `${side}Tabs`
    const raw = await store.get(key)

    if (isValidPersistedPaneTabs(raw)) {
      // Validate paths exist, fall back for any that don't
      const restored = await Promise.all(
        raw.tabs.map(async (tab) => {
          const { location, pending, landOnServer } = await restoreTabLocation(tab, pathExistsFn, livePathFn)
          const columnWidths = parseColumnWidthsState(tab.columnWidths)
          return { tab: { ...tab, ...location, columnWidths }, pending, landOnServer }
        }),
      )
      return {
        tabs: restored.map(({ tab }) => tab),
        activeTabId: raw.activeTabId,
        registryPendingTabIds: restored.filter(({ pending }) => pending).map(({ tab }) => tab.id),
        landOnServerByTabId: landingsByTabId(restored),
      }
    }

    // TODO(2026-04-01): remove migration
    // Migration from old scalar keys
    const path = ((await store.get(`${side}Path`)) as string) || DEFAULT_PATH
    const volumeId = ((await store.get(`${side}VolumeId`)) as string) || DEFAULT_VOLUME_ID
    const sortBy = parseSortColumn(await store.get(`${side}SortBy`))
    const viewMode = parseViewMode(await store.get(`${side}ViewMode`))
    const { location, pending, landOnServer } = await restoreTabLocation({ path, volumeId }, pathExistsFn, livePathFn)

    const tab: PersistedTab = {
      id: crypto.randomUUID(),
      path: location.path,
      volumeId: location.volumeId,
      sortBy,
      sortOrder: defaultSortOrders[sortBy],
      viewMode,
      pinned: false,
    }

    return {
      tabs: [tab],
      activeTabId: tab.id,
      registryPendingTabIds: pending ? [tab.id] : [],
      landOnServerByTabId: landingsByTabId([{ tab, landOnServer }]),
    }
  } catch {
    const id = crypto.randomUUID()
    return {
      tabs: [
        {
          id,
          path: DEFAULT_PATH,
          volumeId: DEFAULT_VOLUME_ID,
          sortBy: DEFAULT_SORT_BY,
          sortOrder: defaultSortOrders[DEFAULT_SORT_BY],
          viewMode: 'full',
          pinned: false,
        },
      ],
      activeTabId: id,
      registryPendingTabIds: [],
    }
  }
}

/** Saves tab state for a pane side. */
export async function savePaneTabs(side: 'left' | 'right', paneTabs: PersistedPaneTabs): Promise<void> {
  try {
    const store = await getStore()
    await store.set(`${side}Tabs`, paneTabs)
    await store.save()
  } catch {
    // Silently fail
  }
}
