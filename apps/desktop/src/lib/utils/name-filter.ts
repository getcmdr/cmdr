/**
 * A name filter's text, in Cmdr's house syntax (the Search dialog's scope field speaks it too):
 * comma-separated patterns, each prefixed with `!` to leave its names out, so
 * `*.jpg, *.png, !*.tmp` takes the photos and drops the temp files. `;` separates too, so text
 * pasted from Total Commander's include list still reads. A pattern holding a separator goes in
 * double quotes (`"Draft, final*"`). Synchronize folders' Filter field and the copy dialog's
 * "Only some files" both read it. Matching is the backend's (`crates/cmdr-fs/src/name_filter.rs`):
 * whole-name `*` and `?`, case-insensitive. Pure: text to `NameFilter` and back.
 */

import type { NameFilter } from '#lib/tauri-commands/sync.js'

/** One pattern from the field: its text (quotes gone, trimmed) and whether an unquoted `!` led it. */
interface Piece {
  pattern: string
  exclude: boolean
}

/**
 * Splits the field on `,` and `;` outside quotes. A `!` counts only unquoted and before the
 * pattern starts, so `"!important.txt"` takes a name that starts with `!`.
 */
function piecesOf(text: string): Piece[] {
  const out: Piece[] = []
  let current = ''
  let exclude = false
  let quoted = false
  const end = (): void => {
    const pattern = current.trim()
    if (pattern !== '') out.push({ pattern, exclude })
    current = ''
    exclude = false
  }
  for (const char of text) {
    if (char === '"') {
      quoted = !quoted
    } else if (quoted) {
      current += char
    } else if (char === ',' || char === ';') {
      end()
    } else if (char === '!' && !exclude && current.trim() === '') {
      exclude = true
    } else {
      current += char
    }
  }
  end()
  return out
}

/** The field's text as the backend's filter. Empty text (or only separators and `!`s) filters nothing. */
export function parseNameFilter(text: string): NameFilter {
  const pieces = piecesOf(text)
  return {
    include: pieces.filter((piece) => !piece.exclude).map((piece) => piece.pattern),
    exclude: pieces.filter((piece) => piece.exclude).map((piece) => piece.pattern),
  }
}

/** A pattern as the field writes it: quoted when it holds a separator or starts with `!`. */
function quoted(pattern: string): string {
  return /[,;]/.test(pattern) || pattern.startsWith('!') ? `"${pattern}"` : pattern
}

/** A filter back as the field's text, for a loaded preset. Round-trips `parseNameFilter`. */
export function formatNameFilter(filter: NameFilter | undefined): string {
  const include = (filter?.include ?? []).map(quoted)
  const exclude = (filter?.exclude ?? []).map((pattern) => `!${quoted(pattern)}`)
  return [...include, ...exclude].join(', ')
}

/** Whether two filters name the same patterns, in order. */
export function sameNameFilter(a: NameFilter | undefined, b: NameFilter | undefined): boolean {
  const same = (x: string[] | undefined, y: string[] | undefined): boolean => {
    const left = x ?? []
    const right = y ?? []
    return left.length === right.length && left.every((pattern, i) => pattern === right[i])
  }
  return same(a?.include, b?.include) && same(a?.exclude, b?.exclude)
}
