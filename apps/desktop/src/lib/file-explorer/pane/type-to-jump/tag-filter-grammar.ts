/**
 * The quick filter's grammar: what `tag:red,"To do" report` asks for. Pure text work; the matching
 * is Rust's (`crates/cmdr-listing/src/row_filter.rs`), which gets the parsed parts.
 *
 * Words split on spaces. A word starting with `tag:` (any case) holds tags split by commas, each
 * plain or in quotes, where `""` stands for one quote mark; several such words add up. The other
 * words, joined by one space, are the name. A pattern with no `tag:` word is the name verbatim,
 * spaces, quotes, and wildcards included.
 *
 * `tag:` is the same in every language, like the names on the files.
 */

import type { PaneFilter } from '#lib/ipc/bindings.js'

const TAG_WORD = /^tag:/i
/** The last word while `tag:` is being typed, after a space or at the start. */
const TAG_PREFIX_WORD = /(?:^| )(?:t|ta|tag)$/i

/** One tag typed after `tag:`, with where it sits in the pattern (`end` exclusive). */
export interface TagToken {
  /** The tag's name, quotes taken off; empty right after `tag:` or a comma. */
  text: string
  start: number
  end: number
  /** Its closing quote isn't typed yet, so it names no tag so far. */
  isOpen: boolean
}

export interface ParsedFilter {
  tags: TagToken[]
  /** The name half, as Rust matches it. */
  name: string
  /** Whether the pattern has a `tag:` word at all. */
  hasTagWord: boolean
  /** Whether a quote is still open, so Space types a space. */
  isQuoteOpen: boolean
}

/** A tag as the grammar writes it: `isColor` for one of Finder's seven, written in lowercase. */
export interface WritableTag {
  name: string
  isColor: boolean
}

/** The next space from `start`, or the end. */
function nextSpace(pattern: string, start: number): number {
  const space = pattern.indexOf(' ', start)
  return space === -1 ? pattern.length : space
}

/** Reads one tag from `start`: up to the next comma or space outside quotes. */
function readTag(pattern: string, start: number): TagToken {
  let at = start
  let text = ''
  let isOpen = false
  if (pattern[at] === '"') {
    at += 1
    isOpen = true
    while (at < pattern.length) {
      if (pattern[at] !== '"') {
        text += pattern[at]
        at += 1
      } else if (pattern[at + 1] === '"') {
        text += '"'
        at += 2
      } else {
        isOpen = false
        at += 1
        break
      }
    }
  }
  while (at < pattern.length && pattern[at] !== ',' && pattern[at] !== ' ') {
    text += pattern[at]
    at += 1
  }
  return { text, start, end: at, isOpen }
}

/**
 * Reads `pattern`. `wordEnd` is where the word starting at an index ends, for a caller whose words may
 * hold spaces (⌘F's quoted phrases); the quick filter's end at the next space.
 */
export function parseFilter(
  pattern: string,
  wordEnd: (pattern: string, start: number) => number = nextSpace,
): ParsedFilter {
  const tags: TagToken[] = []
  const words: string[] = []
  let hasTagWord = false
  let at = 0
  while (at < pattern.length) {
    if (pattern[at] === ' ') {
      at += 1
    } else if (TAG_WORD.test(pattern.slice(at, at + 4))) {
      hasTagWord = true
      at += 3
      // On the colon, then on each comma: a tag follows either.
      do {
        const tag = readTag(pattern, at + 1)
        tags.push(tag)
        at = tag.end
      } while (pattern[at] === ',')
    } else {
      const end = wordEnd(pattern, at)
      words.push(pattern.slice(at, end))
      at = end
    }
  }
  return {
    tags,
    name: hasTagWord ? words.join(' ') : pattern,
    hasTagWord,
    isQuoteOpen: tags.some((tag) => tag.isOpen),
  }
}

/** The tags a pattern names in full: neither empty nor inside an open quote. */
export function namedTags(parsed: ParsedFilter): string[] {
  return parsed.tags.filter((tag) => !tag.isOpen && tag.text !== '').map((tag) => tag.text)
}

/** What Rust filters by. With `hasTags` off (a drive without tags), `tag:` is plain text. */
export function toPaneFilter(pattern: string, hasTags: boolean): PaneFilter {
  if (!hasTags) return { name: pattern, tags: [], nameFallback: null }
  const parsed = parseFilter(pattern)
  const isTypingTag = TAG_PREFIX_WORD.test(pattern) && !parsed.isQuoteOpen
  return {
    name: parsed.name,
    tags: namedTags(parsed),
    nameFallback: isTypingTag ? parsed.name.replace(TAG_PREFIX_WORD, '').trimEnd() : null,
  }
}

function writeTag(tag: WritableTag): string {
  const name = tag.isColor ? tag.name.toLowerCase() : tag.name
  return /[\s,"]/.test(name) ? `"${name.replaceAll('"', '""')}"` : name
}

/** `tag:red,"To do"`, or nothing for no tags. */
export function writeTags(tags: readonly WritableTag[]): string {
  return tags.length === 0 ? '' : `tag:${tags.map(writeTag).join(',')}`
}

/**
 * `pattern` with exactly `tags` picked, its name kept. The space after the tags is what lets typing
 * go on with a name, where the next letter would otherwise turn `red` into `redr`.
 */
export function withTags(pattern: string, tags: readonly WritableTag[]): string {
  const { name } = parseFilter(pattern)
  return tags.length === 0 ? name : `${writeTags(tags)} ${name}`
}

/** `pattern` split for Jump: the tag words, which go on filtering, and the name, which jumps. */
export function splitTagsAndName(pattern: string): { tags: string; name: string } {
  const parsed = parseFilter(pattern)
  if (!parsed.hasTagWord) return { tags: '', name: pattern }
  const tags = parsed.tags.map((tag) => pattern.slice(tag.start, tag.end)).join(',')
  return { tags: `tag:${tags} `, name: parsed.name }
}
