/**
 * The ONE answer to "is this one of Finder's seven system color tags?", which the Tags cell (dot
 * or pill) and the tag editor (which suggestion is a color the selection already has) both ask.
 *
 * A system color tag's color is 1-7 AND its name is that color's system name. Finder writes the
 * name in the macOS language at the time of tagging and keeps it, so "Piros" on a file tagged on
 * a Hungarian Mac is the red tag even after the Mac (or Cmdr) switches to English. So the names
 * matched are English, Cmdr's own language, and every name macOS ships for that color, read once
 * from Finder's string table (`get_system_tag_color_names`, evidence in
 * `crates/cmdr-file-tools/src/tag_editor/platform/macos_color_names.rs`). Names match by `tagKey`
 * (case and Unicode form folded), ends trimmed.
 *
 * The same read brings red's name on this Mac today ({@link currentRedTagName}).
 */

import type { TagRef } from '#lib/ipc/bindings.js'
import { tString } from '#lib/intl/messages.svelte.js'
import { getAppLogger } from '#lib/logging/logger.js'
import { getSystemTagColorNames } from '#lib/tauri-commands/index.js'
import { tagKey } from '../tags/tag-key'
import { isColoredTag } from './tag-dots-utils'

const log = getAppLogger('fileExplorer')

/** The English names Finder writes for color index 1-7 (`system_color_name` in `crates/cmdr-file-tools/src/tags.rs`, plus en-GB's "Grey"). */
const ENGLISH_COLOR_NAMES: Record<number, readonly string[]> = {
  1: ['Gray', 'Grey'],
  2: ['Green'],
  3: ['Purple'],
  4: ['Blue'],
  5: ['Yellow'],
  6: ['Red'],
  7: ['Orange'],
}

/** Per color index, the menu catalog key of its name in Cmdr's language. */
const LOCALIZED_COLOR_KEYS = {
  1: 'menu.tag.gray',
  2: 'menu.tag.green',
  3: 'menu.tag.purple',
  4: 'menu.tag.blue',
  5: 'menu.tag.yellow',
  6: 'menu.tag.red',
  7: 'menu.tag.orange',
} as const

/** Every name macOS gives each color, slot 0 for gray; empty until read (and off macOS). Reactive, so the cells redraw once it lands. */
let macosNames = $state<string[][]>([])
/** The name Finder gives a red tag on this Mac today; `null` until read, off macOS, and where macOS doesn't say. */
let currentRed = $state<string | null>(null)
let loading: Promise<void> | null = null

/** Reads macOS's names once per window. Safe to call again; later calls share the first read. */
export function loadSystemTagColorNames(): Promise<void> {
  loading ??= getSystemTagColorNames()
    .then((names) => {
      take(names.byColor, names.currentRed)
    })
    .catch((error: unknown) => {
      log.warn('Reading the system tag color names threw, so only English and Cmdr’s names match: {error}', { error })
    })
  return loading
}

function take(byColor: string[][], red: string | null): void {
  macosNames = byColor.map((forColor) => forColor.map((name) => tagKey(name)))
  currentRed = red
}

/**
 * The name Finder writes for a red tag today, in the SYSTEM's language ("Rot" on a German Mac,
 * whatever Cmdr speaks), or `null` while it isn't known. Reactive, and never a call to the backend.
 */
export function currentRedTagName(): string | null {
  return currentRed
}

const keyOf = (name: string): string => tagKey(name.trim())

/** Whether `tag` is one of Finder's seven system color tags (see the module comment). */
export function isSystemColorTag(tag: TagRef): boolean {
  if (!isColoredTag(tag)) return false
  const name = keyOf(tag.name)
  if (macosNames[tag.color - 1]?.includes(name)) return true
  const key = LOCALIZED_COLOR_KEYS[tag.color as keyof typeof LOCALIZED_COLOR_KEYS]
  return [...ENGLISH_COLOR_NAMES[tag.color], tString(key)].some((candidate) => keyOf(candidate) === name)
}

/** Test seam: what `get_system_tag_color_names` would have answered. */
export function setSystemTagColorNamesForTest(byColor: string[][], red: string | null = null): void {
  take(byColor, red)
}
