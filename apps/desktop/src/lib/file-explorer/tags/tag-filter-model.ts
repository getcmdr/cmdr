/**
 * "Filter by tag…"'s model, pure so Vitest drives every rule: which rows the popover lists and in
 * what order, which are picked, and the pattern a pick writes. The pick itself lives in the quick
 * filter's pattern (`../pane/type-to-jump/tag-filter-grammar.ts`), ❌ never here: a tag checked in
 * the popover and one typed after `tag:` are the same state.
 */

import type { ListingTag } from '#lib/ipc/bindings.js'
import { getUiLocale } from '#lib/intl/locale.js'
import { isSystemColorTag } from '../selection/system-color-tags.svelte'
import { namedTags, parseFilter, withTags } from '../pane/type-to-jump/tag-filter-grammar'
import { tagKey } from './tag-key'

/** Finder's own order for its seven colors, by color index. */
const COLOR_ORDER = [6, 7, 5, 2, 4, 3, 1]

export interface TagFilterRow extends ListingTag {
  key: string
  isPicked: boolean
}

function colorRank(tag: ListingTag): number {
  return isSystemColorTag(tag) ? COLOR_ORDER.indexOf(tag.color) : COLOR_ORDER.length
}

/** The color tags in Finder's order, then the others from A to Z. */
export function sortedTags<Tag extends ListingTag>(tags: readonly Tag[]): Tag[] {
  return [...tags].sort((a, b) => colorRank(a) - colorRank(b) || a.name.localeCompare(b.name, getUiLocale()))
}

/** A tag's name the way the filter writes it: a color in lowercase, any other as spelled. */
export function typedName(tag: ListingTag): string {
  return isSystemColorTag(tag) ? tag.name.toLowerCase() : tag.name
}

/**
 * The popover's rows: every tag on the folder's rows, `known`, plus a picked one the last file just
 * lost (`gone`), with no items, so it can still be unpicked. `pickedTagKeys` are the picked ones' keys.
 */
export function tagFilterRows(
  known: readonly ListingTag[],
  gone: readonly ListingTag[],
  pickedTagKeys: readonly string[],
): TagFilterRow[] {
  const here = new Set(known.map((tag) => tagKey(tag.name)))
  const lost = gone.filter((tag) => {
    const key = tagKey(tag.name)
    return !here.has(key) && pickedTagKeys.includes(key)
  })
  return sortedTags([...known, ...lost.map((tag) => ({ ...tag, count: 0 }))]).map((tag) => {
    const key = tagKey(tag.name)
    return { ...tag, key, isPicked: pickedTagKeys.includes(key) }
  })
}

/** The keys of the tags `pattern` names in full. */
export function pickedKeys(pattern: string): string[] {
  return namedTags(parseFilter(pattern)).map(tagKey)
}

/** `pattern` with `row` picked, or unpicked when it was. Whatever it names that isn't a row goes. */
export function togglePick(pattern: string, rows: readonly TagFilterRow[], row: TagFilterRow): string {
  const inOrder = [...new Set(pickedKeys(pattern))].flatMap(
    (key) => rows.find((r) => r.key === key && r.isPicked) ?? [],
  )
  const picks = row.isPicked ? inOrder.filter((r) => r.key !== row.key) : [...inOrder, row]
  return withTags(
    pattern,
    picks.map((tag) => ({ name: tag.name, isColor: isSystemColorTag(tag) })),
  )
}

/** `pattern` with no tag, its name kept. */
export function clearPicks(pattern: string): string {
  return withTags(pattern, [])
}
