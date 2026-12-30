/**
 * The three extension lists of Settings › Opening files, one per Enter row: Archives (`zip`),
 * Documents and packages (`ooxml`), and App bundles (`bundle`). The ONE home of each row's
 * built-in extensions, plus the pure work on the person's edits: merge, parse (with the quiet
 * fixes), validate, diff, and the fold into the backend's `ArchiveExtensionOverrides`.
 *
 * Storage is a DELTA per row (`behavior.archiveExtensions.<row>`): `+ktmod` added, `-cbr` removed.
 * An empty delta is the defaults, so a built-in a later release adds still reaches someone who
 * edited their list. Extensions are lowercase with no leading dot; inner dots stay (`tar.gz`).
 *
 * Pure (no store, no Svelte): the live lists are `archive-extension-state.svelte.ts`.
 */

import type { ArchiveExtensionOverrides } from '#lib/tauri-commands/index.js'
import { SNIFFED_ARCHIVE_SUFFIXES, SUPPORTED_ARCHIVE_SUFFIXES } from '../volume/archive-paths'

/** The Enter rows, which are also the extension lists. */
export type ArchiveFormatKey = 'zip' | 'ooxml' | 'bundle'

export const ARCHIVE_FORMAT_KEYS: readonly ArchiveFormatKey[] = ['zip', 'ooxml', 'bundle']

/** One row's stored edits: `+ext` added, `-ext` removed. */
export type ExtensionDelta = readonly string[]

export type DeltasByRow = Readonly<Record<ArchiveFormatKey, ExtensionDelta>>

export const NO_DELTAS: DeltasByRow = Object.freeze({ zip: [], ooxml: [], bundle: [] })

/**
 * Archive-based documents and app packages people mean as one thing, not a folder: Office files,
 * e-books, comic books (a renamed zip, RAR, 7z, or tar), Java/Android/iOS apps, browser and editor
 * extensions, Python wheels, and disk images (Enter mounts one, as Finder does). ❗ Each must be in the backend's archive suffix table (a test holds
 * this), so Browse really steps inside; one the backend doesn't flag `isArchive` would make Browse
 * quietly launch the app instead.
 */
const OOXML_DEFAULTS: readonly string[] = [
  'docx',
  'xlsx',
  'pptx',
  'epub',
  'cbz',
  'cbr',
  'cb7',
  'cbt',
  'jar',
  'apk',
  'ipa',
  'xpi',
  'vsix',
  'whl',
  'dmg',
  'iso',
  'pkg',
]
/** macOS bundle directory extensions (a folder macOS presents as one item). */
const BUNDLE_DEFAULTS: readonly string[] = ['app', 'bundle', 'framework']
/** The archive formats people know best, named first in the classifier.s list. */
const ZIP_DEFAULTS_FIRST: readonly string[] = ['zip', '7z', 'rar', 'tar', 'tar.gz']
/**
 * Every browsable archive suffix the documents row doesn't claim, dot dropped (`tar.gz` stays
 * whole): the best-known first, then the rest in the suffix table's order.
 */
const ZIP_DEFAULTS: readonly string[] = [
  ...ZIP_DEFAULTS_FIRST,
  ...SUPPORTED_ARCHIVE_SUFFIXES.map((suffix) => suffix.slice(1)).filter(
    (extension) => !OOXML_DEFAULTS.includes(extension) && !ZIP_DEFAULTS_FIRST.includes(extension),
  ),
]

const DEFAULTS: Readonly<Record<ArchiveFormatKey, readonly string[]>> = {
  zip: ZIP_DEFAULTS,
  ooxml: OOXML_DEFAULTS,
  bundle: BUNDLE_DEFAULTS,
}

/** The archive rows: the ones the backend hears about. Bundles are the frontend's Enter policy only. */
const ARCHIVE_ROWS: readonly ArchiveFormatKey[] = ['zip', 'ooxml']

/** Every built-in archive or document extension (the backend's table, dot dropped). */
const BUILT_IN_ARCHIVE_EXTENSIONS: ReadonlySet<string> = new Set([...ZIP_DEFAULTS, ...OOXML_DEFAULTS])

/**
 * Extensions no list may name: an `.exe` may hold a self-extracting archive, which only its bytes
 * can tell, so it has its own probe (`SNIFFED_ARCHIVE_SUFFIXES`) and can't be an archive by name.
 */
const RESERVED_EXTENSIONS: ReadonlySet<string> = new Set(SNIFFED_ARCHIVE_SUFFIXES.map((s) => s.slice(1)))

/** A row's built-in extensions, best-known first (the field sorts them alphabetically). */
export function defaultExtensions(row: ArchiveFormatKey): readonly string[] {
  return DEFAULTS[row]
}

/**
 * Whether `extension` can be matched against a file name: lowercase-agnostic, no leading dot, no
 * empty part (`tar..gz`, `zip.`), and no slash, backslash, whitespace, or control character.
 */
export function isValidExtension(extension: string): boolean {
  if (extension === '' || extension.startsWith('.') || extension.endsWith('.') || extension.includes('..')) {
    return false
  }
  // eslint-disable-next-line no-control-regex -- control characters are exactly what this refuses
  return !/[/\\\s\u0000-\u001f\u007f]/u.test(extension)
}

/**
 * Whether `extension` would shadow the sniffed tier: `exe` itself, or one ending in it (`foo.exe`,
 * which `x.foo.exe` would match before `.exe`'s probe could).
 */
function isReservedExtension(extension: string): boolean {
  return [...RESERVED_EXTENSIONS].some((reserved) => extension === reserved || extension.endsWith(`.${reserved}`))
}

/**
 * One delta entry read back, or `null` for one a hand edit broke (no sign, a bad extension, an
 * added `.exe`). Stray spaces and a leading dot are forgiven. ❗ The Rust loader seed reads an
 * entry the same way (`apps/desktop/src-tauri/src/settings/archive_extensions.rs`).
 */
function readDeltaEntry(entry: string): { sign: '+' | '-'; extension: string } | null {
  const trimmed = entry.trim()
  const sign = trimmed.charAt(0)
  const extension = trimmed.slice(1).trim().replace(/^\.+/u, '').toLowerCase()
  if ((sign !== '+' && sign !== '-') || !isValidExtension(extension)) return null
  if (sign === '+' && isReservedExtension(extension)) return null
  return { sign, extension }
}

/**
 * The row's list after the person's edits: the built-ins in their order minus the removed ones,
 * then the added ones alphabetically. A malformed entry (a hand-edited `settings.json`) is skipped,
 * and a `-x` for an extension the row doesn't have by default means nothing.
 */
export function mergeExtensions(row: ArchiveFormatKey, delta: ExtensionDelta): string[] {
  const defaults = DEFAULTS[row]
  const removed = new Set<string>()
  const added = new Set<string>()
  for (const entry of delta) {
    const read = readDeltaEntry(entry)
    if (read === null) continue
    if (read.sign === '-') removed.add(read.extension)
    else if (!defaults.includes(read.extension)) added.add(read.extension)
  }
  return [...defaults.filter((extension) => !removed.has(extension)), ...[...added].sort()]
}

/** The edits that turn the row's built-ins into `list`: `-x` for each one dropped, `+x` for each added. */
export function diffExtensions(row: ArchiveFormatKey, list: readonly string[]): string[] {
  const defaults = DEFAULTS[row]
  const removed = defaults.filter((extension) => !list.includes(extension)).map((extension) => `-${extension}`)
  const added = [...new Set(list)]
    .filter((extension) => !defaults.includes(extension))
    .map((extension) => `+${extension}`)
  return [...removed.sort(), ...added.sort()]
}

/** How a field shows a list: alphabetical, each with its dot, `, `-joined. */
export function formatExtensions(list: readonly string[]): string {
  return [...list]
    .sort()
    .map((extension) => `.${extension}`)
    .join(', ')
}

/** One comma-separated item of a field, after the quiet fixes. */
export type ParsedItem =
  /** A usable extension (lowercase, no dot). Might still be reserved or in another row: `validateRows` says. */
  | { kind: 'extension'; extension: string }
  /** Something that can't be an extension (a space inside, a slash), kept as typed so it stays visible. */
  | { kind: 'invalid'; text: string }
  /** Only dots: nothing left once the dot comes off. */
  | { kind: 'onlyDots'; text: string }

/**
 * Splits a field's text into items, quietly fixing what has one clear meaning: stray spaces, a
 * missing or extra leading dot, uppercase, an empty item (`zip,,rar`), and a repeat within the
 * row. Commas and line breaks both separate. Anything else stays as typed, for `validateRows`.
 */
export function parseExtensions(text: string): ParsedItem[] {
  const items: ParsedItem[] = []
  const seen = new Set<string>()
  for (const raw of text.split(/[,\n\r]/u)) {
    const trimmed = raw.trim()
    if (trimmed === '') continue
    const extension = trimmed.replace(/^\.+/u, '').toLowerCase()
    if (extension === '') {
      items.push({ kind: 'onlyDots', text: trimmed })
    } else if (!isValidExtension(extension)) {
      items.push({ kind: 'invalid', text: trimmed })
    } else if (!seen.has(extension)) {
      seen.add(extension)
      items.push({ kind: 'extension', extension })
    }
  }
  return items
}

/** The usable extensions among a row's items. */
export function extensionsOf(items: readonly ParsedItem[]): string[] {
  return items.flatMap((item) => (item.kind === 'extension' ? [item.extension] : []))
}

/** A field's text after the quiet fixes: alphabetical, each extension with its dot, `, `-joined. */
export function formatParsed(items: readonly ParsedItem[]): string {
  const shown = items.map((item) => (item.kind === 'extension' ? `.${item.extension}` : item.text))
  const sortKey = (value: string): string => value.replace(/^\.+/u, '').toLowerCase()
  return shown.sort((a, b) => (sortKey(a) < sortKey(b) ? -1 : sortKey(a) > sortKey(b) ? 1 : 0)).join(', ')
}

/** Why a row can't be saved. The field shows one at a time, the first it finds. */
export type RowProblem =
  | { kind: 'invalid'; text: string }
  | { kind: 'onlyDots' }
  | { kind: 'reserved'; extension: string }
  /** The same extension is in `otherRow` too; that row gets the mirror problem. */
  | { kind: 'duplicate'; extension: string; otherRow: ArchiveFormatKey }

export type ProblemsByRow = Readonly<Record<ArchiveFormatKey, RowProblem | null>>

/**
 * Each row's first problem, or `null` when it can be saved. A row's own items come first (in
 * order); then an extension that another row names too, which both rows report.
 */
export function validateRows(rows: Readonly<Record<ArchiveFormatKey, readonly ParsedItem[]>>): ProblemsByRow {
  const lists = {
    zip: extensionsOf(rows.zip),
    ooxml: extensionsOf(rows.ooxml),
    bundle: extensionsOf(rows.bundle),
  }
  const problemOf = (row: ArchiveFormatKey): RowProblem | null => {
    for (const item of rows[row]) {
      if (item.kind === 'invalid') return { kind: 'invalid', text: item.text }
      if (item.kind === 'onlyDots') return { kind: 'onlyDots' }
      if (isReservedExtension(item.extension)) return { kind: 'reserved', extension: item.extension }
    }
    for (const extension of [...lists[row]].sort()) {
      const otherRow = ARCHIVE_FORMAT_KEYS.find((other) => other !== row && lists[other].includes(extension))
      if (otherRow !== undefined) return { kind: 'duplicate', extension, otherRow }
    }
    return null
  }
  return { zip: problemOf('zip'), ooxml: problemOf('ooxml'), bundle: problemOf('bundle') }
}

/**
 * The three rows' edits as the backend takes them. ❗ Rust's loader seed
 * (`apps/desktop/src-tauri/src/settings/archive_extensions.rs`) folds the same way, entry reading
 * included, so the startup seed and every live push agree; a test on each side pins the cases.
 * - `addedArchives` / `addedDocuments`: the `+x` in the Archives / Documents row whose `x` isn't
 *   built-in. The row matters: a zip with a Documents name registers as a document, with a
 *   document's guards. One in both rows (a hand edit; `validateRows` refuses it) is a document.
 * - `removed`: the built-ins with a `-x` in their own archive row (where `x` is one of that row's
 *   defaults) and no `+x` in either archive row, so moving `.cbz` from Documents to Archives is
 *   neither.
 *
 * The bundle row never counts: bundles are folders, and a `.cbz` moved to App bundles doesn't make
 * a file browsable, so it's removed for the backend like any other.
 */
export function toOverrides(deltas: DeltasByRow): ArchiveExtensionOverrides {
  const plus: Record<'zip' | 'ooxml', Set<string>> = { zip: new Set(), ooxml: new Set() }
  const minus = new Set<string>()
  for (const row of ARCHIVE_ROWS) {
    for (const entry of deltas[row]) {
      const read = readDeltaEntry(entry)
      if (read === null) continue
      if (read.sign === '+') plus[row as 'zip' | 'ooxml'].add(read.extension)
      else if (DEFAULTS[row].includes(read.extension)) minus.add(read.extension)
    }
  }
  const added = (extensions: Set<string>, unless: ReadonlySet<string>): string[] =>
    [...extensions].filter((extension) => !BUILT_IN_ARCHIVE_EXTENSIONS.has(extension) && !unless.has(extension)).sort()
  return {
    addedArchives: added(plus.zip, plus.ooxml),
    addedDocuments: added(plus.ooxml, new Set()),
    removed: [...minus].filter((extension) => !plus.zip.has(extension) && !plus.ooxml.has(extension)).sort(),
  }
}
