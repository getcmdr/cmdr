/** An item's name for a sentence or a title: long ones lose their middle, so the extension stays. */
import { lastName } from '#lib/path/grammar.js'
import { shownName } from '#lib/path/escape.js'
import { shortenMiddle } from '#lib/utils/shorten-middle.js'

/** Enough for nearly every name, and four of them still fit a dialog's paragraph. */
const MAX_LENGTH = 40

/** ❗ Plain text: a caller building HTML escapes it. */
export function shortItemName(path: string): string {
  return shortName(lastName(path))
}

/** {@link shortItemName} for a name that comes alone: whatever it holds, no part of it is a path. */
export function shortName(name: string): string {
  return shortenMiddle(shownName(name), MAX_LENGTH, (text) => text.length)
}
