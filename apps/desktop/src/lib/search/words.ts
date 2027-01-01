/**
 * The words a Filename-mode search asks for: the dialog's copy of how Rust splits them
 * (`crates/cmdr-search/src/words.rs`), for the two things it does without asking the backend, ordering
 * a finished live run and keeping a phrase whole beside a `tag:` word.
 *
 * ❌ Never for deciding what matches: that's Rust's. Both are held to the same cases
 * (`crates/cmdr-search/src/words_cases.json`).
 */

import { getPlatform } from '#lib/platform/index.js'

export interface ParsedWords {
  /** Each word or quoted phrase once, in the order typed. */
  words: string[]
  /** The whole text as one phrase, its quotation marks gone. */
  phrase: string
}

/** Whether text in Filename mode is a pattern, which keeps its old meaning, rather than words. */
export function hasWildcard(text: string): boolean {
  return /[*?]/.test(text)
}

/**
 * Where the phrase opening at `start` (its quotation mark) ends, after the mark that closes it. `""`
 * inside is a quotation mark, and a phrase nobody closed runs to the end.
 */
export function phraseEnd(text: string, start: number): number {
  let at = start + 1
  while (at < text.length) {
    if (text[at] !== '"') at += 1
    else if (text[at + 1] === '"') at += 2
    else return at + 1
  }
  return at
}

/** What the phrase between `start` and `end` says. */
function readPhrase(text: string, start: number, end: number): string {
  const inside = text.slice(start + 1, end).replaceAll('""', '\0')
  return inside.replace('"', '').replaceAll('\0', '"')
}

/**
 * Splits `text` into words. Rust also writes the home folder as `~`, which this leaves alone: it
 * decides what matches, and no band.
 */
export function parseWords(text: string, backslashSeparates = getPlatform() === 'windows'): ParsedWords {
  const separator = backslashSeparates ? /[\s/\\]/ : /[\s/]/
  const trimmed = text.trim()
  const words = new Set<string>()
  let phrase = ''
  let at = 0
  while (at < trimmed.length) {
    let end = at + 1
    let word = trimmed[at]
    if (trimmed[at] === '"') {
      end = phraseEnd(trimmed, at)
      word = readPhrase(trimmed, at, end)
      if (word !== '') words.add(word)
    } else if (!separator.test(trimmed[at])) {
      while (end < trimmed.length && !separator.test(trimmed[end])) end += 1
      word = trimmed.slice(at, end)
      words.add(word)
    }
    phrase += word
    at = end
  }
  const all = [...words]
  return { words: all, phrase: all.length === 1 ? all[0] : phrase }
}

/**
 * `text` as one phrase, for a search that means exactly what was typed (quick find, ⌘⇧F). A pattern
 * goes as it is, and nothing typed stays nothing.
 */
export function asPhrase(text: string): string {
  const trimmed = text.trim()
  return trimmed === '' || hasWildcard(trimmed) ? text : `"${trimmed.replaceAll('"', '""')}"`
}
