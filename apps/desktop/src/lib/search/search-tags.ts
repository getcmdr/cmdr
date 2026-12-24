/**
 * What a search's text asks of Finder tags: `tag:red,"To do" report`, read by the pane filter's own
 * grammar (`tag-filter-grammar.ts`), so one syntax works in both places. It holds in every mode: a
 * `tag:` word beside a wildcard, a regular expression, or the AI's pattern.
 */

import { hasCapability } from '#lib/platform/index.js'
import { namedTags, parseFilter, writeTags } from '#lib/file-explorer/pane/type-to-jump/tag-filter-grammar.js'
import { currentRedTagName } from '#lib/file-explorer/selection/system-color-tags.svelte.js'
import type { QueryDialogEmptyExample } from '#lib/query-ui/query-dialog-config.js'

export interface SearchText {
  /** The tags it names; a match carries any of them. */
  tags: string[]
  /** What's left to match names by. */
  name: string
  /** Whether it has a `tag:` word at all, finished or not. */
  hasTagWord: boolean
}

/** Splits the text. Where files have no Finder tags, `tag:` is plain text, as in the pane filter. */
export function readSearchText(text: string): SearchText {
  if (!hasCapability('colorTags')) return { tags: [], name: text, hasTagWord: false }
  const parsed = parseFilter(text)
  const tags = namedTags(parsed)
  // `tag:` alone, still being typed. Its empty name would ask for every file there is.
  if (tags.length === 0 && parsed.name === '') return { tags, name: text, hasTagWord: parsed.hasTagWord }
  return { tags, name: parsed.name, hasTagWord: parsed.hasTagWord }
}

/**
 * The empty dialog's example of a search by tag: red, under the name macOS writes on the files
 * here (`tag:rot` on a German Mac), since a tag matches by its stored name. None where files have
 * no tags or that name isn't known: an example that finds nothing teaches the wrong thing.
 */
export function tagExamples(): QueryDialogEmptyExample[] {
  const red = currentRedTagName()
  if (red === null || !hasCapability('colorTags')) return []
  const query = writeTags([{ name: red, isColor: true }])
  return [{ label: query, mode: 'filename', query }]
}
