// Synchronize folders (⌥⇧F5): the dialog's session (the walk, the grid, actions, options, the
// content pass, the review, and the run), the saved presets, and the last settings. The work, the plan, and the
// guards are the backend's (`src-tauri/src/sync/`, `crates/cmdr-sync`); these are pass-throughs.

import {
  commands,
  events,
  type ActionRefusal,
  type CompareBy,
  type CompareOptions,
  type GuardOutcome,
  type GuardRefusal,
  type ModeDeviation,
  type NameFilter,
  type NodeKind,
  type PlanAction,
  type PresetMove,
  type PresetSaveRefusal,
  type SummaryGroup,
  type SyncActionChanged,
  type SyncContentProgress,
  type SyncCounts,
  type SyncDeleteRoutes,
  type SyncDeleteVia,
  type SyncEntry,
  type SyncError,
  type SyncLastSettings,
  type SyncLocation,
  type SyncMode,
  type SyncOpened,
  type SyncPreset,
  type SyncReady,
  type SyncReview,
  type SyncRoute,
  type SyncRow,
  type SyncRowRange,
  type SyncRowsPage,
  type SyncShowFilters,
  type SyncSide,
  type SyncStartedAnswer,
  type SyncSummary,
  type SyncViewChanged,
  type SyncWalkProgress,
  type SyncWarning,
  type UndecidedReason,
  type Verdict,
} from '#lib/ipc/bindings.js'
import { forwardIpc, listenEvent } from './ipc-types'

export type {
  ActionRefusal,
  CompareBy,
  CompareOptions,
  GuardOutcome,
  GuardRefusal,
  ModeDeviation,
  NameFilter,
  NodeKind,
  PlanAction,
  PresetMove,
  PresetSaveRefusal,
  SummaryGroup,
  SyncActionChanged,
  SyncContentProgress,
  SyncCounts,
  SyncDeleteRoutes,
  SyncDeleteVia,
  SyncEntry,
  SyncError,
  SyncLastSettings,
  SyncLocation,
  SyncMode,
  SyncOpened,
  SyncPreset,
  SyncReady,
  SyncReview,
  SyncRoute,
  SyncRow,
  SyncRowRange,
  SyncRowsPage,
  SyncShowFilters,
  SyncSide,
  SyncStartedAnswer,
  SyncSummary,
  SyncViewChanged,
  SyncWalkProgress,
  SyncWarning,
  UndecidedReason,
  Verdict,
}

/** A typed answer the dialog words itself: the value, or why there is none. */
export type SyncResult<T, E = SyncError> = { ok: true; value: T } | { ok: false; error: E }

function result<T, E>(res: { status: 'ok'; data: T } | { status: 'error'; error: E }): SyncResult<T, E> {
  return res.status === 'ok' ? { ok: true, value: res.data } : { ok: false, error: res.error }
}

/**
 * Opens a session comparing two folders and starts walking both trees. Answers its id at once;
 * `onSyncWalkProgress` reports each side, and {@link syncWaitReady} hears how the walk ended.
 *
 * `proposal` is the id `propose_sync` made, carried by the dialog (`null` for a person's own). The
 * backend holds the proposal and credits the run itself, so this can only point at one.
 */
export async function syncOpen(
  left: SyncLocation,
  right: SyncLocation,
  mode: SyncMode,
  options: CompareOptions,
  proposal: string | null,
): Promise<SyncResult<SyncOpened>> {
  return result(await commands.syncOpen(left, right, mode, options, proposal))
}

/** Waits for the session's walk or pass, then answers the grid's size, the counts, and the review. */
export async function syncWaitReady(sessionId: string): Promise<SyncResult<SyncReady>> {
  return result(await commands.syncWaitReady(sessionId))
}

/** Cancels the session's running walk, content pass, or source check; answers whether one ran. */
export async function syncCancel(sessionId: string): Promise<SyncResult<boolean>> {
  return result(await commands.syncCancel(sessionId))
}

/** Ends the session (the dialog closed); answers whether it was open. */
export const syncClose = forwardIpc(() => commands.syncClose)

/** Visible rows `fromRow..fromRow + count` of the grid (at most 500), and the grid's size. */
export async function syncGetRows(
  sessionId: string,
  fromRow: number,
  count: number,
): Promise<SyncResult<SyncRowsPage>> {
  return result(await commands.syncGetRows(sessionId, fromRow, count))
}

/**
 * Opens or closes a folder row of comparison `generation` (the page its id came from); answers the
 * grid's new size, or `staleRows` when the rows were rebuilt since.
 */
export async function syncSetExpanded(
  sessionId: string,
  generation: number,
  itemId: number,
  expanded: boolean,
): Promise<SyncResult<SyncViewChanged>> {
  return result(await commands.syncSetExpanded(sessionId, generation, itemId, expanded))
}

/** The show filters (`→ = ≠ ←`, duplicates, singles); answers the grid's new size and the counts. */
export async function syncSetFilters(
  sessionId: string,
  filters: SyncShowFilters,
): Promise<SyncResult<SyncViewChanged>> {
  return result(await commands.syncSetFilters(sessionId, filters))
}

/**
 * The person's action for a row of comparison `generation` (the page its id came from), cascading to
 * a folder's subtree. Answers the visible rows to draw again, `actionRefused` with the plan's typed
 * reason, or `staleRows` when the rows were rebuilt since.
 */
export async function syncSetAction(
  sessionId: string,
  generation: number,
  itemId: number,
  action: PlanAction,
): Promise<SyncResult<SyncActionChanged>> {
  return result(await commands.syncSetAction(sessionId, generation, itemId, action))
}

/** Puts a row of comparison `generation` (and its subtree) back to the plan's action. */
export async function syncResetAction(
  sessionId: string,
  generation: number,
  itemId: number,
): Promise<SyncResult<SyncActionChanged>> {
  return result(await commands.syncResetAction(sessionId, generation, itemId))
}

/**
 * New mode and options: re-walks when Subfolders or hidden files changed, else re-classifies (or
 * only re-plans). Answers as {@link syncWaitReady}; `busy` while a walk or pass runs.
 */
export async function syncSetOptions(
  sessionId: string,
  mode: SyncMode,
  options: CompareOptions,
): Promise<SyncResult<SyncReady>> {
  return result(await commands.syncSetOptions(sessionId, mode, options))
}

/** Compares the content of every pair whose sizes match; Cancel keeps what it settled. */
export async function syncCompareContents(sessionId: string): Promise<SyncResult<SyncReady>> {
  return result(await commands.syncCompareContents(sessionId))
}

/** The confirmation: the plan in groups, the guards' refusals and warnings, and each side's delete route. */
export async function syncSummary(sessionId: string): Promise<SyncResult<SyncReview>> {
  return result(await commands.syncSummary(sessionId))
}

/**
 * Runs the reviewed plan as one Sync operation (queue row, progress, pause, cancel), credited to who
 * the session says: the person, or the proposer (mixed when the plan changed since). `guardRefused`
 * while the guards refuse it; copies whose source changed since the comparison are left out and counted.
 * `acceptHiddenLinks`: the person chose to go on where nobody can tell a share's links from its folders.
 * `acceptedRemovalsPlan`: the `planRevision` of the review whose deletes past the limit the person
 * accepted, for this start alone (`null`: nothing accepted). A plan changed since answers `reviewChanged`.
 */
export async function syncStart(
  sessionId: string,
  progressIntervalMs: number,
  acceptHiddenLinks: boolean,
  acceptedRemovalsPlan: number | null,
): Promise<SyncResult<SyncStartedAnswer>> {
  return result(await commands.syncStart(sessionId, progressIntervalMs, acceptHiddenLinks, acceptedRemovalsPlan))
}

/** A session's walk moved on: one side's totals, at most every 100 ms per side. */
export const onSyncWalkProgress = listenEvent(() => events.syncWalkProgress)

/** A session's content pass moved on: at most every 250 ms, and once with `done`. */
export const onSyncContentProgress = listenEvent(() => events.syncContentProgress)

/** The saved presets, top to bottom. */
export const getSyncPresets = forwardIpc(() => commands.getSyncPresets)

/**
 * Saves a preset at the end of the list, or over the one with its name where that stands. Answers
 * the list after, or `listFull` past the cap.
 */
export async function saveSyncPreset(preset: SyncPreset): Promise<SyncResult<SyncPreset[], PresetSaveRefusal>> {
  return result(await commands.saveSyncPreset(preset))
}

/** Deletes a preset. Answers the list after. */
export const deleteSyncPreset = forwardIpc(() => commands.deleteSyncPreset)

/** Renames a preset in place; a preset already called `name` is replaced. Answers the list after. */
export const renameSyncPreset = forwardIpc(() => commands.renameSyncPreset)

/** Move up / Move down: swaps a preset with its neighbor. Answers the list after. */
export const moveSyncPreset = forwardIpc(() => commands.moveSyncPreset)

/** The settings the dialog last had (mode, options, show filters), or `null` before the first save. */
export const getSyncLastSettings = forwardIpc(() => commands.getSyncLastSettings)

/** Remembers the dialog's settings for the next ⌥⇧F5. */
export const saveSyncLastSettings = forwardIpc(() => commands.saveSyncLastSettings)
