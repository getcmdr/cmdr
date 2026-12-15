/**
 * Where the AI suggestions dialog was (#1929): each group's cursor row and scroll, and the group
 * the person last worked in. Reopening the dialog, after a reveal closed it or after a restart,
 * lands there, which is what makes "reveal closes the dialog" cheap.
 *
 * - **A row is remembered by PATH, with its index as the hint**, ❌ never the index alone: rows
 *   load in windows, and groups change as they're decided. `resolveRememberedIndex` maps it back
 *   onto the group as it is now: the path where it is, else the old index, else the nearest row.
 * - **Never fails an open.** A place that can't be read is an empty one; a group that's gone is
 *   pruned on the next save.
 * - Persisted in `app-status.json` (`loadSuggestedOpsPlace` / `saveSuggestedOpsPlace`), debounced
 *   here, since the cursor and the scroll move often.
 */

import { SvelteMap, SvelteSet } from 'svelte/reactivity'
import {
  loadSuggestedOpsPlace,
  saveSuggestedOpsPlace,
  type SuggestedOpsGroupPlace,
  type SuggestedOpsPlace,
} from '#lib/app-status-store.js'

/** How long the place waits for the cursor or the scroll to settle before it's written. */
const SAVE_DEBOUNCE_MS = 400

/** The rows a group holds right now: the loaded window. */
export interface HeldRows {
  offset: number
  ops: ReadonlyArray<{ sourcePath: string }>
}

/** Each group's cursor row in this open of the dialog. */
const cursors = new SvelteMap<number, number>()
/** The groups whose cursor this open has put back, so their list restores its scroll once. */
const restored = new SvelteSet<number>()
let remembered: SuggestedOpsPlace = { activeGroupId: null, groups: {} }
let loaded = false
let liveGroups: readonly number[] = []
let saveTimer: ReturnType<typeof setTimeout> | undefined

/**
 * Where row `place` is in a group of `total` rows, given the rows `held` now: its path if the
 * held window has it, else its old index, clamped to the group. `-1` for an empty group.
 */
export function resolveRememberedIndex(
  place: Pick<SuggestedOpsGroupPlace, 'path' | 'index'>,
  total: number,
  held: HeldRows,
): number {
  if (total <= 0) return -1
  const found = held.ops.findIndex((op) => op.sourcePath === place.path)
  if (found >= 0) return held.offset + found
  return Math.min(Math.max(place.index, 0), total - 1)
}

/** Reads the remembered place once per session; later opens reuse what this window holds. */
export async function loadPlace(): Promise<void> {
  if (loaded) return
  remembered = await loadSuggestedOpsPlace()
  loaded = true
}

/** A fresh open of the dialog: no group has a cursor yet until its rows land. */
export function startPlaceRound(): void {
  cursors.clear()
  restored.clear()
}

/** Whether this open put the group's cursor back yet (`restoreCursor`). Reactive. */
export function isPlaceRestored(groupId: number): boolean {
  return restored.has(groupId)
}

/** The group the person last worked in, if it's remembered. */
export function rememberedActiveGroup(): number | null {
  return remembered.activeGroupId
}

/** What's remembered about `groupId`, if anything. */
export function rememberedPlace(groupId: number): SuggestedOpsGroupPlace | undefined {
  return remembered.groups[String(groupId)]
}

/** The group's cursor row: its first row until it's been placed. */
export function cursorOf(groupId: number): number {
  return cursors.get(groupId) ?? 0
}

/**
 * Puts the group's cursor back where it was, against the rows `held` now, and returns the row.
 * A group with no memory starts on its first row.
 */
export function restoreCursor(groupId: number, total: number, held: HeldRows): number {
  const place = rememberedPlace(groupId)
  const index = place ? resolveRememberedIndex(place, total, held) : total > 0 ? 0 : -1
  cursors.set(groupId, Math.max(index, 0))
  restored.add(groupId)
  return index
}

function groupPlace(groupId: number): SuggestedOpsGroupPlace {
  const key = String(groupId)
  const place = remembered.groups[key] ?? { path: '', index: 0, scrollTop: 0 }
  remembered.groups[key] = place
  return place
}

/** The cursor moved to row `index` (`path` when its row is loaded): remember it, and this group as the one in use. */
export function setCursor(groupId: number, index: number, path: string | null): void {
  cursors.set(groupId, index)
  const place = groupPlace(groupId)
  place.index = index
  if (path !== null) place.path = path
  remembered.activeGroupId = groupId
  scheduleSave()
}

/** The group's list scrolled. */
export function rememberScroll(groupId: number, scrollTop: number): void {
  groupPlace(groupId).scrollTop = Math.max(0, Math.round(scrollTop))
  scheduleSave()
}

/** The groups still waiting, after a re-read: a save keeps only these. */
export function setLiveGroups(groupIds: readonly number[]): void {
  liveGroups = [...groupIds]
}

function scheduleSave(): void {
  clearTimeout(saveTimer)
  saveTimer = setTimeout(() => void flushPlaceSave(liveGroups), SAVE_DEBOUNCE_MS)
}

/** Writes the place now, keeping only the groups in `live`. */
export async function flushPlaceSave(live: readonly number[]): Promise<void> {
  clearTimeout(saveTimer)
  // eslint-disable-next-line svelte/prefer-svelte-reactivity -- transient local for one save; nothing renders from it
  const keep = new Set(live.map(String))
  const groups: Record<string, SuggestedOpsGroupPlace> = {}
  for (const [id, place] of Object.entries(remembered.groups)) if (keep.has(id)) groups[id] = place
  const activeGroupId =
    remembered.activeGroupId !== null && keep.has(String(remembered.activeGroupId)) ? remembered.activeGroupId : null
  remembered = { activeGroupId, groups }
  await saveSuggestedOpsPlace(remembered)
}

/** Test-only: a fresh session, nothing loaded. */
export function _resetPlaceForTesting(): void {
  clearTimeout(saveTimer)
  cursors.clear()
  restored.clear()
  remembered = { activeGroupId: null, groups: {} }
  loaded = false
  liveGroups = []
}
