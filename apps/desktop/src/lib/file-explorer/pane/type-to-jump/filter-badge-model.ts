/**
 * What the Filter badge says, pure so Vitest drives it: the pattern in spans, the parts that name no
 * tag here in quiet text, a long tag list shortened, and the ONE hint after it. The badge says why
 * when the rows can't: every row shows while a tag is still being typed, or when no file has it.
 *
 * `TypeToJumpIndicator.svelte` draws it, and `filterHintText` is the same hint for the pane's live region.
 */

import type { ListingTag } from '#lib/ipc/bindings.js'
import { formatUnitList } from '#lib/intl/list-format.js'
import { tString } from '#lib/intl/messages.svelte.js'
import { sortedTags, typedName } from '../../tags/tag-filter-model'
import { tagKey } from '../../tags/tag-key'
import { parseFilter, type TagToken } from './tag-filter-grammar'

/** More tags than this and the badge shows the first `SHORTENED_TO`. */
const MAX_TAGS = 3
const SHORTENED_TO = 2
/** How many tags an unfinished one can still become are named. */
const MAX_CANDIDATES = 3

export interface BadgeInput {
  pattern: string
  /** The pane's rows can hold Finder tags; without them `tag:` is plain text. */
  hasTags: boolean
  /** The tags on the pane's rows, `null` until they're read. */
  known: readonly ListingTag[] | null
  /** The keys of the tags the rows are filtered by now. */
  filteringTagKeys: readonly string[]
  /** No name matched the last word, which may be the start of `tag:`. */
  usedFallback: boolean
  /** ⌃S's caret shows: the pattern is being edited, so all of it has to. */
  hasCaret: boolean
  /** "Filter by tag…" is open, so an empty badge shows where to type. */
  isPopoverOpen: boolean
}

export interface BadgeSpan {
  text: string
  /** It names no tag here (yet), so it filters nothing. */
  isQuiet: boolean
}

export type BadgeHint =
  /** No name held the start of `tag:`. */
  | { kind: 'noNames' }
  | { kind: 'readingTags' }
  | { kind: 'noTagsHere' }
  /** `tag:` with nothing after it: a tag to try. */
  | { kind: 'typeTag'; example: string }
  /** The tags the unfinished one can become. */
  | { kind: 'candidates'; tags: ListingTag[] }
  | { kind: 'unknownTag'; name: string }
  /** A name only: ⌘⇧F takes it into the subfolders. */
  | { kind: 'quickFind' }

export interface FilterBadge {
  spans: BadgeSpan[]
  hint: BadgeHint | null
}

function hintFor(input: BadgeInput, hasTagWord: boolean, unresolved: TagToken | undefined): BadgeHint | null {
  if (input.usedFallback) return { kind: 'noNames' }
  if (!hasTagWord) return input.pattern === '' ? null : { kind: 'quickFind' }
  if (unresolved === undefined) return null
  if (input.known === null) return { kind: 'readingTags' }
  if (input.known.length === 0) return { kind: 'noTagsHere' }
  const tags = sortedTags(input.known)
  if (unresolved.text === '') return { kind: 'typeTag', example: typedName(tags[0]) }
  const start = tagKey(unresolved.text)
  const candidates = tags.filter((tag) => tagKey(tag.name).startsWith(start)).slice(0, MAX_CANDIDATES)
  return candidates.length > 0
    ? { kind: 'candidates', tags: candidates }
    : { kind: 'unknownTag', name: unresolved.text }
}

/** `pattern` cut into spans, the `quiet` tags apart. */
function spansOf(pattern: string, quiet: readonly TagToken[]): BadgeSpan[] {
  const spans: BadgeSpan[] = []
  let at = 0
  for (const tag of quiet) {
    spans.push({ text: pattern.slice(at, tag.start), isQuiet: false })
    spans.push({ text: pattern.slice(tag.start, tag.end), isQuiet: true })
    at = tag.end
  }
  spans.push({ text: pattern.slice(at), isQuiet: false })
  return spans.filter((span) => span.text !== '')
}

/** `tag:red,orange,… report`: the first tags, and the name whole. */
function shortened(pattern: string, tags: readonly TagToken[], name: string, quiet: readonly TagToken[]): BadgeSpan[] {
  const shown = tags.slice(0, SHORTENED_TO)
  const spans = shown.flatMap((tag, index) => [
    { text: index === 0 ? 'tag:' : ',', isQuiet: false },
    { text: pattern.slice(tag.start, tag.end), isQuiet: quiet.includes(tag) },
  ])
  return [...spans, { text: name === '' ? ',…' : `,… ${name}`, isQuiet: false }]
}

export function filterBadge(input: BadgeInput): FilterBadge {
  const { pattern, known, filteringTagKeys } = input
  if (!input.hasTags) {
    return { spans: spansOf(pattern, []), hint: pattern === '' ? null : { kind: 'quickFind' } }
  }
  if (pattern === '' && input.isPopoverOpen) return { spans: [{ text: 'tag:', isQuiet: true }], hint: null }

  const { tags, name, hasTagWord } = parseFilter(pattern)
  const namesOne = new Set([...(known ?? []).map((tag) => tagKey(tag.name)), ...filteringTagKeys])
  const quiet = tags.filter((tag) => tag.isOpen || !namesOne.has(tagKey(tag.text)))
  const typed = tags.filter((tag) => tag.text !== '')
  return {
    spans:
      typed.length > MAX_TAGS && !input.hasCaret ? shortened(pattern, typed, name, quiet) : spansOf(pattern, quiet),
    hint: hintFor(input, hasTagWord, quiet.at(-1)),
  }
}

/** The hint as a sentence for the pane's live region, or `null` where the match count says it all. */
export function filterHintText(hint: BadgeHint | null): string | null {
  switch (hint?.kind) {
    case undefined:
    case 'quickFind':
      return null
    case 'noNames':
      return tString('fileExplorer.tagFilter.hint.noNames', { tag: (parts: unknown[]) => parts.join('') })
    case 'readingTags':
      return tString('fileExplorer.tagFilter.reading')
    case 'noTagsHere':
      return tString('fileExplorer.tagFilter.hint.noTagsHere')
    case 'typeTag':
      return tString('fileExplorer.tagFilter.hint.typeTag', { example: hint.example })
    case 'candidates':
      return formatUnitList(hint.tags.map((tag) => tag.name))
    case 'unknownTag':
      return tString('fileExplorer.tagFilter.hint.unknownTag', { name: hint.name })
  }
}
