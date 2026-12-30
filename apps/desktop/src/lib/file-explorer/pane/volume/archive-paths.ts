/**
 * Archive-path vocabulary: which suffixes make a name an archive, which of those
 * are writable, and the two boundary checks (`pathCrossesArchiveBoundary` /
 * `pathInsideArchive`) every archive-aware site picks between. Pure string work, no
 * I/O: a leaf `volume-capabilities.ts` and its consumers build on. Besides the path it
 * reads two session facts: which `.exe` files the backend confirmed
 * (`confirmed-sfx-archives.svelte.ts`), and the person's edits to the suffix table
 * (`archive-extension-overrides.svelte.ts`, Settings › Opening files).
 */

import type { ArchiveExtensionOverrides } from '#lib/tauri-commands/index.js'
import { archiveExtensionOverrides } from './archive-extension-overrides.svelte'
import { isConfirmedSfxArchive } from './confirmed-sfx-archives.svelte'

/**
 * The BUILT-IN archive-name SUFFIXES, MIRRORING the backend's `format_for_name`
 * (`crates/cmdr-fs/src/archive_format.rs`). Kept in lockstep — the FE does the
 * cheap suffix pre-filter, the backend stat- and magic-confirms on actual
 * navigation. Suffix-based (not just the last `.ext`) and longest-first, so
 * `.tar.gz` is a tar, never `.tar` nor a single compressed file named `x.tar`.
 * The checks below read it through `nameVerdict`, which applies the
 * person's added and removed extensions; this table stays the built-ins alone.
 */
export const SUPPORTED_ARCHIVE_SUFFIXES: readonly string[] = [
  '.tar.gz',
  '.tar.bz2',
  '.tar.xz',
  '.tar.zst',
  '.tar.lz4',
  '.tar.br',
  '.tar.z',
  '.tgz',
  '.tbz2',
  '.tbz',
  '.txz',
  '.tzst',
  '.tlz4',
  '.tbr',
  '.tz',
  '.taz',
  '.tar',
  '.zip',
  '.7z',
  '.lzh',
  '.lha',
  '.cab',
  '.rar',
  // A disk image: a read-only folder of its volume's files, or of its volumes.
  '.dmg',
  '.iso',
  // A macOS installer package.
  '.pkg',
  // Comic book archives: a renamed RAR, 7z, tar, or zip.
  '.cbr',
  '.cb7',
  '.cbt',
  '.cbz',
  // Zip containers that are a DOCUMENT or an app package rather than an archive
  // the user assembled. Browsable and writable, like any zip: see below.
  '.docx',
  '.xlsx',
  '.pptx',
  '.jar',
  '.apk',
  '.epub',
  '.ipa',
  '.xpi',
  '.vsix',
  '.whl',
  // A single compressed file: a read-only folder holding the one decompressed
  // file. After every tar alias, so `.tar.gz` stays a tar. `.z` is `.Z`, since
  // the match is case-insensitive.
  '.bz2',
  '.zst',
  '.lz4',
  '.gz',
  '.xz',
  '.br',
  '.z',
]

/**
 * The WRITABLE archive suffixes: every zip. That's `.zip`, `.cbz` (a zip its owner
 * assembled from images), and the document containers and app packages (`.docx`,
 * `.epub`, `.jar`, …, the backend's `ArchiveFormat::Ooxml`), which are zips too and
 * editable since #1736. tar, 7z, LZH, cabinets, RAR, disk images, and a single `.gz` are browse +
 * extract only, so a pane inside one gets the read-only archive capability. Mirrors
 * the backend write chokepoint (`archive_edit::ensure_zip_writable`); what keeps an
 * edited document intact is the backend's: `crates/cmdr-archive/DETAILS.md` §
 * "Document containers are zips you can edit".
 */
export const WRITABLE_ARCHIVE_SUFFIXES: readonly string[] = [
  '.zip',
  '.cbz',
  '.docx',
  '.xlsx',
  '.pptx',
  '.jar',
  '.apk',
  '.epub',
  '.ipa',
  '.xpi',
  '.vsix',
  '.whl',
]

/**
 * The SNIFF-CONFIRMED suffixes, MIRRORING the backend's `sniffed_format_for_name`
 * (`crates/cmdr-fs/src/archive_format.rs`): a name that MAY hold an archive, which only
 * its bytes can say. A self-extracting RAR is an `.exe` with the archive appended.
 * ❗ Never part of `SUPPORTED_ARCHIVE_SUFFIXES`: an `.exe` row is a plain file (`isArchive`
 * false, no Enter popup), and Enter probes it (`probeSfxArchive`) instead.
 */
export const SNIFFED_ARCHIVE_SUFFIXES: readonly string[] = ['.exe']

/** Whether `name` MAY hold a self-extracting archive (an `.exe`): worth one probe on Enter. */
export function mayHoldSfxArchive(name: string): boolean {
  return SNIFFED_ARCHIVE_SUFFIXES.some((s) => nameHasSuffix(name, s))
}

/**
 * The `.exe` a listing of `path` enters that the backend hasn't confirmed this session, as its
 * path, or `null`: the leftmost `.exe` segment, with no archive boundary at or before it (an
 * `.exe` inside a zip is the zip's entry). A restored tab, history, or Go to path reaches into one
 * without Enter's probe, so the listing asks first.
 */
export function unconfirmedSfxArchiveOf(path: string): string | null {
  const segments = path.split('/')
  const exeAt = segments.findIndex(mayHoldSfxArchive)
  if (exeAt === -1) return null
  const boundary = archiveBoundaryIndex(segments)
  if (boundary !== -1 && boundary <= exeAt) return null
  return segments.slice(0, exeAt + 1).join('/')
}

/**
 * The archive `path` is at or inside when its name is one the person ADDED (Settings › Opening
 * files), else `null`. Such a name says no format, so the write gate waits on the backend's word
 * (`confirmed-writable-archives.svelte.ts`). Pure, no I/O.
 */
export function addedArchiveOf(path: string): string | null {
  const segments = path.split('/')
  const boundary = archiveBoundaryIndex(segments)
  if (boundary === -1 || !isUserAddedArchiveName(segments[boundary])) return null
  return segments.slice(0, boundary + 1).join('/')
}

/**
 * The index of the first segment that is an archive boundary: one carrying a supported archive
 * extension, or an `.exe` the backend confirmed. `-1` when none. Leftmost wins, as in the backend.
 */
export function archiveBoundaryIndex(segments: readonly string[]): number {
  return segments.findIndex(
    (segment, index) =>
      hasSupportedArchiveExtension(segment) || isConfirmedSfxArchive(segments.slice(0, index + 1).join('/')),
  )
}

/** The overrides `nameVerdict` last read, as suffixes with their dot. */
let effective: { from: ArchiveExtensionOverrides; removed: ReadonlySet<string>; added: readonly string[] } | null = null

function effectiveFor(overrides: ArchiveExtensionOverrides): NonNullable<typeof effective> {
  if (effective?.from === overrides) return effective
  effective = {
    from: overrides,
    removed: new Set(overrides.removed.map((extension) => `.${extension}`)),
    added: [...overrides.addedArchives, ...overrides.addedDocuments].map((extension) => `.${extension}`),
  }
  return effective
}

/** The longest of `suffixes` that `name` ends with (after a real stem), or `null`. */
function longestSuffixOf(name: string, suffixes: readonly string[]): string | null {
  let longest: string | null = null
  for (const suffix of suffixes) {
    if (nameHasSuffix(name, suffix) && (longest === null || suffix.length > longest.length)) longest = suffix
  }
  return longest
}

/**
 * What `name` says about being an archive NOW, with the person's edits (Settings › Opening
 * files) applied, exactly as the backend's runtime table decides (`matching_suffix_in` in
 * `crates/cmdr-fs/src/archive_format.rs`): the LONGEST matching suffix wins, built-in and added
 * alike, and when it's a built-in the person removed, the name is a plain file (removing `.tar.gz`
 * doesn't make `x.tar.gz` a `.gz`). `added` means an archive whose format only its bytes say.
 */
function nameVerdict(name: string): 'builtIn' | 'added' | null {
  if (namesALaterRarPart(name)) return null
  const { removed, added } = effectiveFor(archiveExtensionOverrides())
  const builtIn = longestSuffixOf(name, SUPPORTED_ARCHIVE_SUFFIXES)
  const addedSuffix = added.length === 0 ? null : longestSuffixOf(name, added)
  if (addedSuffix !== null && (builtIn === null || addedSuffix.length > builtIn.length)) return 'added'
  return builtIn !== null && !removed.has(builtIn) ? 'builtIn' : null
}

/**
 * Whether `name` is an archive only because the person added its extension: its format is
 * unknown until the backend reads its bytes, so its writability is the backend's word
 * (`confirmed-writable-archives.svelte.ts`), never its name's.
 */
export function isUserAddedArchiveName(name: string): boolean {
  return nameVerdict(name) === 'added'
}

/** Whether `name` ends with `suffix` and has a real stem before it. */
function nameHasSuffix(name: string, suffix: string): boolean {
  const lower = name.toLowerCase()
  return lower.endsWith(suffix) && lower.length > suffix.length
}

/**
 * Whether `name` is `<stem>.partN.rar` with N above one (leading zeros don't
 * count): a later volume of a multi-volume RAR set, which only its first part
 * opens. Mirrors the backend's `names_a_later_rar_part`; both are held to
 * `crates/cmdr-fs/src/archive_continuation_cases.txt`.
 */
function namesALaterRarPart(name: string): boolean {
  const match = /^(.+)\.part(\d+)\.rar$/.exec(name.toLowerCase())
  if (!match) return false
  const number = match[2].replace(/^0+/, '')
  return number !== '' && number !== '1'
}

/**
 * Whether `name` is a LATER part of a multi-volume RAR set, by name alone: a
 * later `<stem>.partN.rar`, or an old-style `<stem>.r00`–`<stem>.r99`. Never an
 * archive (only the first part opens the set), and dimmed in a listing. ❌ Not
 * `.s00` and beyond: `.s19` is a firmware file. Mirrors the backend's
 * `is_archive_continuation_name`; both are held to
 * `crates/cmdr-fs/src/archive_continuation_cases.txt`.
 */
export function isArchiveContinuationName(name: string): boolean {
  return namesALaterRarPart(name) || /^.+\.r\d\d$/i.test(name)
}

/**
 * True if `name`'s suffix is a supported archive format (case-insensitive), with the person's
 * added and removed extensions applied. Mirrors the backend's `has_supported_archive_extension`,
 * including its rule that a later RAR part (`x.part2.rar`) is a plain file, not an archive.
 */
export function hasSupportedArchiveExtension(name: string): boolean {
  return nameVerdict(name) !== null
}

/** True if `name` is a WRITABLE archive (zip, `.cbz`); tar, 7z, and RAR return false. */
export function isWritableArchiveName(name: string): boolean {
  return WRITABLE_ARCHIVE_SUFFIXES.some((s) => nameHasSuffix(name, s))
}

/**
 * Whether `path` is AT or inside a supported archive — the WIDE half of the pair,
 * a pure extension-only string check (NO I/O) mirroring the backend's
 * `path_crosses_archive_boundary`: ANY path component (not just the last)
 * carrying a supported archive extension crosses. `/a/foo.zip` (the archive root)
 * and `/a/foo.zip/inner` both return true; `/a` (a plain folder that merely
 * CONTAINS `foo.zip`) does not.
 *
 * This is the ENTER-IT question, so it's what a site gating on the PANE's path
 * wants: a pane sitting at `/a/foo.zip` is showing the archive's contents, and
 * a git lookup, a disk-space query, or a write-capability row must treat it as
 * such. For a site that operates ON a path — preview it, move it, rename it —
 * reach for `pathInsideArchive` instead: the `.zip` file itself is an ordinary
 * file there.
 *
 * This is a lower bound the backend corrects: a real directory literally named
 * `foo.zip`, or a mislabeled non-archive file, is NOT decidable here (it needs a
 * stat + magic sniff). The FE uses it only for read-only capability gating, where
 * a false "read-only" is safe (the backend rejects a genuinely writable-target
 * mistake) and a missed one is caught by the backend `ReadOnlyDevice` net.
 */
export function pathCrossesArchiveBoundary(path: string): boolean {
  return archiveBoundaryIndex(path.split('/')) !== -1
}

/**
 * Whether `path` points at something strictly INSIDE a supported archive — the
 * NARROW half, mirroring the backend's `path_is_inside_archive`. True only when
 * the archive boundary is followed by a non-empty inner path:
 * `/a/foo.zip/inner` yes, `/a/foo.zip` (and `/a/foo.zip/`) no.
 *
 * The distinction is load-bearing, in the backend's own words: an archive-inner
 * path has no real file behind it, while the `.zip` file ITSELF is a regular file
 * that must be copied, moved, renamed, previewed, and Quick Looked exactly like
 * any other. Sites that operate ON a path use this one; sites that navigate INTO
 * a path use `pathCrossesArchiveBoundary`.
 *
 * Gets sharper the more zip-container formats Cmdr browses: with `.docx` a
 * supported suffix, the wide check here would refuse Quick Look on every Word
 * document, which is what this half exists to prevent.
 */
export function pathInsideArchive(path: string): boolean {
  const segments = path.split('/')
  const boundary = archiveBoundaryIndex(segments)
  if (boundary === -1) return false
  // A trailing slash leaves an empty segment, which is still the archive ROOT —
  // so ask for a non-empty inner component rather than just a longer array.
  return segments.slice(boundary + 1).some((segment) => segment.length > 0)
}

/** Whether `name` is a disk image's (`.dmg`, `.iso`), which several texts call by its own name. */
export function isDiskImageName(name: string): boolean {
  return nameHasSuffix(name, '.dmg') || nameHasSuffix(name, '.iso')
}

/** Whether `name` is a macOS installer package's (`.pkg`), which several texts call by its own name. */
export function isInstallerPackageName(name: string): boolean {
  return nameHasSuffix(name, '.pkg')
}

/**
 * The disk image or installer package `path` is at or inside, as its path, or `null`: the
 * innermost one, which is the one a listing of `path` reads. Both have an app of their own to
 * go to when Cmdr can't read them. Pure, no I/O.
 */
export function imageOrInstallerOf(path: string): string | null {
  const segments = path.split('/')
  const at = segments.findLastIndex((name) => isDiskImageName(name) || isInstallerPackageName(name))
  return at === -1 ? null : segments.slice(0, at + 1).join('/')
}

/**
 * The display name of the archive a path is at or inside: the FIRST path segment
 * carrying a supported archive extension (leftmost wins, matching the backend's
 * boundary resolution and `pathCrossesArchiveBoundary`), so `/a/photos.zip/inner/x.jpg`
 * returns `photos.zip`. Falls back to the path's basename when no segment is an
 * archive (a caller should only reach here for an in-archive path, but the
 * fallback keeps it total). Pure, no I/O.
 */
export function archiveNameFromPath(path: string): string {
  const all = path.split('/')
  const boundary = archiveBoundaryIndex(all)
  if (boundary !== -1 && all[boundary].length > 0) return all[boundary]
  const segments = all.filter((s) => s.length > 0)
  return segments.length > 0 ? segments[segments.length - 1] : path
}

/**
 * The root of the archive a path is at or inside: the path up to and including
 * the FIRST archive-extension segment, so `/a/photos.zip/inner/x.jpg` returns
 * `/a/photos.zip` (leftmost wins, as in `folderContainingArchive`). `null` when no
 * segment is an archive. Pure, no I/O.
 */
export function archiveRootOf(path: string): string | null {
  const segments = path.split('/')
  const boundary = archiveBoundaryIndex(segments)
  return boundary === -1 ? null : segments.slice(0, boundary + 1).join('/')
}

/**
 * App and code packages that normally carry a signature (or, for a wheel, a `RECORD` of
 * hashes) over their entries, so any edit inside one breaks it: it may not install or run
 * until it's signed again. Cmdr still edits them (#1736); the delete and copy dialogs say
 * so first. `crates/cmdr-archive/DETAILS.md` § "Document containers are zips you can edit".
 */
const SIGNED_PACKAGE_SUFFIXES: readonly string[] = ['.apk', '.ipa', '.jar', '.vsix', '.whl', '.xpi']

/** Whether `path` is at or inside a signed app or code package (`.jar`, `.apk`, …). Pure, by name. */
export function isInsideSignedPackage(path: string): boolean {
  const root = archiveRootOf(path)
  if (root === null) return false
  const name = root.slice(root.lastIndexOf('/') + 1).toLowerCase()
  return SIGNED_PACKAGE_SUFFIXES.some((suffix) => name.endsWith(suffix) && name.length > suffix.length)
}

/**
 * The real folder on disk that CONTAINS the archive a path is at or inside: the
 * directory holding the FIRST archive-extension segment, so
 * `/a/b/photos.zip/inner/x.jpg` and `/a/b/photos.zip` both return `/a/b`. The
 * leftmost-wins rule matches `pathCrossesArchiveBoundary` and the backend's boundary
 * resolution, so a nested `foo.tar/bar.zip/…` resolves against the outer tar.
 *
 * Returns `'/'` when the archive sits at the filesystem root, and the path
 * unchanged when no segment is an archive (a caller should only reach here for an
 * in-archive path, but the fallback keeps it total). Pure, no I/O.
 */
export function folderContainingArchive(path: string): string {
  const segments = path.split('/')
  const boundary = archiveBoundaryIndex(segments)
  if (boundary === -1) return path
  const parent = segments.slice(0, boundary).join('/')
  return parent === '' ? '/' : parent
}
