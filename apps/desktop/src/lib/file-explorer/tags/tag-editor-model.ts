/**
 * The tag editor's model (the ⌃T popover), pure so Vitest drives every rule: which rows it
 * lists, each row's tri-state (Finder's all-have rule across a selection), what Space and ⌫
 * stage, what typing filters to, and the edits Return sends. Nothing here writes; the apply is
 * Rust's (`edit_tags`), one write per file and one undoable operation.
 *
 * Names match by `tagKey`, the same fold the backend uses (`cmdr_fs::finder_tags::tag_key`):
 * case and Unicode form folded away, everything else exact. So "project alpha" typed is the
 * existing "Project Alpha", never a near-duplicate. Which suggestion is a system color tag is the
 * Tags cell's own predicate (`isSystemColorTag`).
 */

import type { TagEditRequest, TagRef, TagsOnSelection } from '#lib/ipc/bindings.js'
import { isSystemColorTag } from '../selection/system-color-tags.svelte'
import { tagKey } from './tag-key'

/** A tag's state across the selection: on every item, on some, or on none. */
export type TagState = 'all' | 'some' | 'none'

export interface TagRow {
  /** The comparison key (`tagKey`). */
  key: string
  /** The spelling shown and written. */
  name: string
  /** Finder's color index, `0` none … `7` orange. */
  color: number
  /** How many readable items carry it now. */
  count: number
  /** Its state as read. */
  initial: TagState
  /** Its state once Return applies. */
  staged: TagState
  /** Made in this popover (no file carries it yet). */
  isNew: boolean
}

export { tagKey }

/** A name a tag can have: not blank, no line break (Finder's format reads it as the color separator). */
export function isWritableTagName(name: string): boolean {
  return name.trim() !== '' && !/[\r\n]/.test(name)
}

function stateOf(count: number, readable: number): TagState {
  if (count === 0) return 'none'
  return count >= readable ? 'all' : 'some'
}

/**
 * The popover's rows: the selection's own tags first, in the order it shows them, then every
 * other known tag (Cmdr's, Finder's, the seven colors), each name once.
 */
export function buildRows(selection: TagsOnSelection, suggestions: TagRef[]): TagRow[] {
  const readable = Math.max(selection.itemCount - selection.unreadable - selection.gone, 0)
  const rows: TagRow[] = []
  const seen = new Set<string>()
  for (const tag of selection.tags) {
    const key = tagKey(tag.name)
    if (seen.has(key)) continue
    seen.add(key)
    const initial = stateOf(tag.count, readable)
    rows.push({ key, name: tag.name, color: tag.color, count: tag.count, initial, staged: initial, isNew: false })
  }
  // A system color the list already has under another language's name ("Piros" and "Red") is
  // listed once: they're one tag to Finder's eye, the dot.
  const systemColors = new Set(rows.filter((row) => isSystemColorTag(row)).map((row) => row.color))
  for (const tag of suggestions) {
    const key = tagKey(tag.name)
    if (seen.has(key) || !isWritableTagName(tag.name)) continue
    if (isSystemColorTag(tag)) {
      if (systemColors.has(tag.color)) continue
      systemColors.add(tag.color)
    }
    seen.add(key)
    rows.push({ key, name: tag.name, color: tag.color, count: 0, initial: 'none', staged: 'none', isNew: false })
  }
  return rows
}

/**
 * What Space does to a row. One item: on and off. Several: a mixed tag goes to all (like the
 * color circles), then none, then back as it was; an all-or-none tag flips.
 */
export function cycled(row: TagRow): TagState {
  switch (row.staged) {
    case 'some':
      return 'all'
    case 'all':
      return 'none'
    case 'none':
      return row.initial === 'some' ? 'some' : 'all'
  }
}

/** The rows whose name holds `query` (folded), the ones starting with it first. An empty query keeps them all. */
export function filterRows<Row extends Pick<TagRow, 'key'>>(rows: Row[], query: string): Row[] {
  const needle = tagKey(query.trim())
  if (needle === '') return rows
  const starting = rows.filter((row) => row.key.startsWith(needle))
  const containing = rows.filter((row) => !row.key.startsWith(needle) && row.key.includes(needle))
  return [...starting, ...containing]
}

/** The row named exactly `query` in any spelling, which Return picks instead of making a near-duplicate. */
export function exactRow(rows: TagRow[], query: string): TagRow | undefined {
  const key = tagKey(query.trim())
  return key === '' ? undefined : rows.find((row) => row.key === key)
}

/** Whether `query` can become a new tag: writable, and no row has that name in any spelling. */
export function canCreate(rows: TagRow[], query: string): boolean {
  return isWritableTagName(query) && exactRow(rows, query) === undefined
}

/** `rows` with a new tag named `name` (trimmed), staged onto every item, at the top. */
export function withNewTag(rows: TagRow[], name: string, color: number): TagRow[] {
  const trimmed = name.trim()
  const row: TagRow = {
    key: tagKey(trimmed),
    name: trimmed,
    color,
    count: 0,
    initial: 'none',
    staged: 'all',
    isNew: true,
  }
  return [row, ...rows]
}

/** What Return sends: an add for each row staged onto every item, a remove for each staged off. */
export function editsOf(rows: TagRow[]): TagEditRequest[] {
  const edits: TagEditRequest[] = []
  for (const row of rows) {
    if (row.staged === row.initial) continue
    if (row.staged === 'all') edits.push({ kind: 'add', name: row.name, color: row.color })
    else if (row.staged === 'none') edits.push({ kind: 'remove', name: row.name })
  }
  return edits
}

/** How many tags an apply adds and removes, for the footer. */
export function pendingCounts(rows: TagRow[]): { adds: number; removes: number } {
  let adds = 0
  let removes = 0
  for (const row of rows) {
    if (row.staged === row.initial) continue
    if (row.staged === 'all') adds += 1
    else if (row.staged === 'none') removes += 1
  }
  return { adds, removes }
}

/** How many readable items a staged row reaches: who gains it on an add, who loses it on a remove. */
export function itemsReached(row: TagRow, readable: number): number {
  if (row.staged === 'all') return readable - row.count
  if (row.staged === 'none') return row.count
  return 0
}
