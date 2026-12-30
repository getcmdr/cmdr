/** How a place's path reads in the "Go to folder" list, and what counts as a path in its box. */

import type { PlaceName, TextPart } from '#lib/ipc/bindings.js'
import { fromUserInput, hostPathFlavor, pathRelativeTo, type PathFlavor } from '#lib/path/grammar.js'
import { displayPath } from '#lib/utils/display-path.js'
import { placeOf } from './place-names'

/**
 * Whether typed text is a path, which goes where it says, or a folder's name, which gets a list.
 * A leading `/` or `~`, `./` and `../`, a lone `.` or `..`, any `<scheme>://`, and a Windows drive
 * or `\\server` on every OS. So `.config` and `src/lib` are names.
 */
export function isPathText(text: string): boolean {
  const typed = fromUserInput(text.trim())
  return /^(?:[/~]|\.\.?(?:\/|$)|[a-z][a-z0-9+.-]*:\/\/|[a-z]:(?:[\\/]|$)|\\\\)/i.test(typed)
}

/** Typed text up to and including its last separator, `''` without one. On Windows `\\` separates too. */
export function folderPart(text: string, flavor: PathFlavor = hostPathFlavor()): string {
  const last = flavor === 'windows' ? Math.max(text.lastIndexOf('/'), text.lastIndexOf('\\')) : text.lastIndexOf('/')
  return text.slice(0, last + 1)
}

/**
 * Whether Tab can complete typed text: anything with a separator in it, so `src/lib` too, which is a
 * name to the list ({@link isPathText}), and a lone `~`, `.`, `..`, or Windows drive. Never a
 * `<scheme>://` address. The backend has the last word (`cmdr_fs::path_completion`).
 */
export function canCompletePath(text: string, flavor: PathFlavor = hostPathFlavor()): boolean {
  const typed = text.trimStart()
  if (/^[a-z][a-z0-9+.-]+:\/\//i.test(typed)) return false
  if (folderPart(typed, flavor) !== '' || /^(?:~|\.\.?$)/.test(typed)) return true
  return flavor === 'windows' && /^[a-z]:$/i.test(typed)
}

/**
 * `path` as a person reads it, a leading `home` as `~`, and one on a server or a phone after its name.
 * The Rust twin is `cmdr_fs::go_to_name`'s.
 */
export function shownPlace(path: string, home: string, places: readonly PlaceName[]): string {
  const place = placeOf(path, places)
  if (place) {
    const below = displayPath(pathRelativeTo(path, place.root) ?? '')
    return below === '' ? place.name : `${place.name}/${below}`
  }
  const shown = displayPath(path)
  if (home === '' || home === '/') return shown
  const shownHome = displayPath(home)
  if (shown === shownHome) return '~'
  const rest = shown.slice(shownHome.length)
  return shown.startsWith(shownHome) && /^[/\\]/.test(rest) ? `~${rest}` : shown
}

/** The last separator that isn't at the very end, or -1. */
function lastSeparator(text: string): number {
  const inside = text.slice(0, -1)
  return Math.max(inside.lastIndexOf('/'), inside.lastIndexOf('\\'))
}

/** A path's own name and the folder it's in, as a row shows them. A root goes by its name, or else its path. */
export function nameAndParent(
  path: string,
  home: string,
  places: readonly PlaceName[],
): { name: string; parent: string } {
  const place = placeOf(path, places)
  if (place && pathRelativeTo(path, place.root) === '') return { name: place.name, parent: '' }
  const shown = displayPath(path)
  const cut = lastSeparator(shown)
  const last = shown.slice(cut + 1)
  const name = last.length > 1 && /[/\\]$/.test(last) ? last.slice(0, -1) : last
  if (shown === '/' || cut === -1) return { name: shown, parent: '' }
  const parent = path.slice(0, path.replace(/\/$/, '').lastIndexOf('/'))
  return { name, parent: shownPlace(parent === '' ? '/' : parent, home, places) }
}

/**
 * `parts` cut before the last folder, so a narrow row can shorten the head and keep the tail whole.
 * The separator goes along with the tail: `~/Projects/arch…/quarterly`.
 */
export function cutBeforeLastFolder(parts: TextPart[]): { head: TextPart[]; tail: TextPart[] } {
  const cut = Math.max(0, lastSeparator(parts.map((part) => part.text).join('')))
  const head: TextPart[] = []
  const tail: TextPart[] = []
  let at = 0
  for (const { text, matched } of parts) {
    const inHead = text.slice(0, Math.max(0, cut - at))
    const inTail = text.slice(inHead.length)
    if (inHead !== '') head.push({ text: inHead, matched })
    if (inTail !== '') tail.push({ text: inTail, matched })
    at += text.length
  }
  return { head, tail }
}
