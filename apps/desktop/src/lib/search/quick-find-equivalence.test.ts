/**
 * Quick find (⌘⇧F) puts its rows in a pane, where people select all and delete, so the phrase it sends
 * has to ask for what the same text asked for as one piece of one name. This holds the text's way
 * there; that Rust finds the same names for both is `crates/cmdr-search/src/engine/tests/words.rs`.
 */

import { beforeEach, describe, expect, it, onTestFinished } from 'vitest'
import { withCapabilities } from '#lib/platform/test-platform.js'
import { quickFindText, readSearchText } from './search-tags'
import { hasWildcard, parseWords } from './words'

/** What the text asked for before there were words: its tags, and one piece of a name. */
function asOnePiece(typed: string) {
  const { tags, name } = readSearchText(typed.trim(), 'regex')
  return { tags, name }
}

/** What quick find asks for, with the phrase read back the way Rust reads it. */
function asQuickFind(typed: string, backslashSeparates: boolean) {
  const { tags, name } = readSearchText(quickFindText(typed).trim(), 'filename')
  if (name === '' || hasWildcard(name)) return { tags, name }
  const { words } = parseWords(name, backslashSeparates)
  return { tags, name: words.length === 1 ? words[0] : words }
}

const PIECES = [
  'a',
  'B',
  ' ',
  '"',
  '""',
  '/',
  '\\',
  '*',
  '?',
  ',',
  'tag:',
  'tag:red',
  'tag:"To do"',
  'caf\u{e9}',
  'e\u{301}',
]

/** Every text of up to four pieces: about 54,000. */
function* everyText(most = 4): Generator<string> {
  let texts = ['']
  for (let length = 1; length <= most; length += 1) {
    texts = texts.flatMap((text) => PIECES.map((piece) => text + piece))
    yield* texts
  }
}

/** The texts quick find would ask something else for. One assertion per text would take minutes. */
function differing(backslashSeparates: boolean): string[] {
  const found: string[] = []
  for (const text of everyText()) {
    if (JSON.stringify(asQuickFind(text, backslashSeparates)) !== JSON.stringify(asOnePiece(text))) found.push(text)
  }
  return found
}

describe('quick find asks for exactly the text typed', () => {
  beforeEach(() => withCapabilities('colorTags'))

  it('with Finder tags', () => {
    expect(differing(false).slice(0, 20)).toEqual([])
  })

  it('without them, where `\\` separates words too', () => {
    onTestFinished(withCapabilities())
    expect(differing(true).slice(0, 20)).toEqual([])
  })

  it('keeps a tag a tag, and the name beside it one phrase', () => {
    expect(quickFindText('tag:red holiday ph')).toBe('tag:red "holiday ph"')
    expect(quickFindText('holiday tag:"To do"')).toBe('tag:"To do" "holiday"')
    expect(quickFindText('tag:red')).toBe('tag:red')
    expect(quickFindText('tag:')).toBe('"tag:"')
  })
})

describe('a pattern in Filename mode', () => {
  beforeEach(() => withCapabilities('colorTags'))

  it('reads its tags and its name as it did before phrases', () => {
    const texts = [...everyText()].filter((text) => hasWildcard(asOnePiece(text).name))
    expect(texts.length).toBeGreaterThan(1_000)
    const moved = texts.filter((text) => {
      const { tags, name } = readSearchText(text.trim(), 'filename')
      return JSON.stringify({ tags, name }) !== JSON.stringify(asOnePiece(text))
    })
    expect(moved.slice(0, 20)).toEqual([])
  })
})
