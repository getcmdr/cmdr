/**
 * Synchronize folders' keys: every one a fixed registry command in `Main window/Synchronize
 * folders` (`#lib/commands/sources/synchronize-folders.ts`), read through `eventMatchesCommand`.
 * Pure: a key to what it asks for, and where it's heard.
 *
 * - `grid` keys act on rows, so only the list hears them: Space, ⌫, R, C, and = are a text field's own.
 * - `dialog` keys work from anywhere in the dialog, a text field included (⌘R, ⌘1, ⌘B, F2, ⌘S, ⌘↩).
 * - `review` is Return on the review step (Start). On the list step Return stays the list's.
 */

import type { CommandId } from '#lib/commands/index.js'
import { eventMatchesCommand } from '#lib/shortcuts/index.js'
import type { SyncShowFilters, SyncSide } from '#lib/tauri-commands/sync.js'
import type { RowActionKind } from './row-actions'

export type SyncKeyIntent =
  /** A row key; `lead` is the row whose own choice it takes (a click on a selected row's arrow), else the cursor's. */
  | { kind: 'row'; action: RowActionKind; lead?: number }
  | { kind: 'view'; side: SyncSide }
  /** Compare by content: the cursor row's two files, side by side in the compare window. */
  | { kind: 'compareFiles' }
  | { kind: 'extend'; delta: -1 | 1 }
  | { kind: 'selectAll' }
  | { kind: 'filter'; key: keyof SyncShowFilters }
  | { kind: 'refresh' }
  | { kind: 'swap' }
  | { kind: 'cycleCompareBy' }
  | { kind: 'toggleSubfolders' }
  | { kind: 'toggleHiddenFiles' }
  | { kind: 'presets' }
  | { kind: 'savePreset' }
  | { kind: 'review' }
  | { kind: 'start' }

export type SyncKeyPlace = 'grid' | 'dialog' | 'review'

interface SyncKey {
  id: CommandId
  place: SyncKeyPlace
  intent: SyncKeyIntent
}

/** The show filters' commands, in the buttons' order (the dialog draws their key hints from it). */
export const FILTER_COMMANDS: Readonly<Record<keyof SyncShowFilters, CommandId>> = {
  leftToRight: 'synchronizeFolders.showLeftToRight',
  equal: 'synchronizeFolders.showEqual',
  differs: 'synchronizeFolders.showDiffers',
  rightToLeft: 'synchronizeFolders.showRightToLeft',
  duplicates: 'synchronizeFolders.showDuplicates',
  singles: 'synchronizeFolders.showSingles',
}

export const SYNC_KEYS: readonly SyncKey[] = [
  { id: 'synchronizeFolders.copyToRight', place: 'grid', intent: { kind: 'row', action: 'copyToRight' } },
  { id: 'synchronizeFolders.copyToLeft', place: 'grid', intent: { kind: 'row', action: 'copyToLeft' } },
  { id: 'synchronizeFolders.delete', place: 'grid', intent: { kind: 'row', action: 'delete' } },
  { id: 'synchronizeFolders.skip', place: 'grid', intent: { kind: 'row', action: 'skip' } },
  { id: 'synchronizeFolders.resetAction', place: 'grid', intent: { kind: 'row', action: 'reset' } },
  { id: 'synchronizeFolders.reverse', place: 'grid', intent: { kind: 'row', action: 'reverse' } },
  { id: 'synchronizeFolders.cycleAction', place: 'grid', intent: { kind: 'row', action: 'cycle' } },
  { id: 'synchronizeFolders.viewLeft', place: 'grid', intent: { kind: 'view', side: 'left' } },
  { id: 'synchronizeFolders.viewRight', place: 'grid', intent: { kind: 'view', side: 'right' } },
  { id: 'synchronizeFolders.compareByContent', place: 'grid', intent: { kind: 'compareFiles' } },
  { id: 'synchronizeFolders.extendUp', place: 'grid', intent: { kind: 'extend', delta: -1 } },
  { id: 'synchronizeFolders.extendDown', place: 'grid', intent: { kind: 'extend', delta: 1 } },
  { id: 'synchronizeFolders.selectAll', place: 'grid', intent: { kind: 'selectAll' } },
  ...(Object.entries(FILTER_COMMANDS) as [keyof SyncShowFilters, CommandId][]).map(([key, id]): SyncKey => ({
    id,
    place: 'dialog',
    intent: { kind: 'filter', key },
  })),
  { id: 'synchronizeFolders.refresh', place: 'dialog', intent: { kind: 'refresh' } },
  { id: 'synchronizeFolders.swapSides', place: 'dialog', intent: { kind: 'swap' } },
  { id: 'synchronizeFolders.cycleCompareBy', place: 'dialog', intent: { kind: 'cycleCompareBy' } },
  { id: 'synchronizeFolders.toggleSubfolders', place: 'dialog', intent: { kind: 'toggleSubfolders' } },
  { id: 'synchronizeFolders.toggleHiddenFiles', place: 'dialog', intent: { kind: 'toggleHiddenFiles' } },
  { id: 'synchronizeFolders.openPresets', place: 'dialog', intent: { kind: 'presets' } },
  { id: 'synchronizeFolders.savePreset', place: 'dialog', intent: { kind: 'savePreset' } },
  { id: 'synchronizeFolders.review', place: 'dialog', intent: { kind: 'review' } },
  { id: 'synchronizeFolders.start', place: 'review', intent: { kind: 'start' } },
]

/**
 * The intent a keypress asks for where it was pressed, or `null`. `inGrid` is focus on the list;
 * `onReview` is the review step showing (the list is gone then, so its keys are too).
 */
export function syncKeyOf(event: KeyboardEvent, where: { inGrid: boolean; onReview: boolean }): SyncKeyIntent | null {
  // A key that finishes an IME composition belongs to the field.
  if (event.isComposing) return null
  for (const key of SYNC_KEYS) {
    if (key.place === 'grid' && (!where.inGrid || where.onReview)) continue
    if (key.place === 'review' && !where.onReview) continue
    if (eventMatchesCommand(event, key.id)) return key.intent
  }
  return null
}
