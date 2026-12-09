/**
 * Utility functions for the transfer (copy/move) dialog. User-facing copy
 * resolves through the i18n catalog (`fileOperations.transferDialog.*`).
 */

import type { TransferOperationType, VolumeInfo } from '#lib/file-explorer/types.js'
import type { MessageKey } from '#lib/intl/keys.gen.js'
import type { WriteConflictEvent } from '#lib/ipc/bindings.js'
import { tString } from '#lib/intl/messages.svelte.js'
import { isPathOnVolume, isPlainFilesystemPath, parentOf, toCanonical } from '#lib/path/canonical.js'
import { shownName, withoutEscapes } from '#lib/path/escape.js'
import { suggestCompressArchiveName } from './transfer-compress-name'
import type { CompressFormat } from './compress-format'
import { isLocalPath, joinPath, parsePath, rootOf, typedSeparators } from '#lib/path/grammar.js'

/**
 * Generates a dialog title with proper pluralization for files and folders.
 * @returns Formatted title string like "Copy 1 file", "Move 2 files and 3 folders"
 */
export function generateTitle(operationType: TransferOperationType, files: number, folders: number): string {
  const parts: string[] = []
  if (files > 0) {
    parts.push(tString('fileOperations.transferDialog.filesPart', { countText: String(files), count: files }))
  }
  if (folders > 0) {
    parts.push(tString('fileOperations.transferDialog.foldersPart', { countText: String(folders), count: folders }))
  }
  if (parts.length === 0) {
    return tString('fileOperations.transferDialog.titleVerbOnly', { verb: operationType })
  }
  const phrase = parts.length === 2 ? tString('fileOperations.shared.andJoin', { a: parts[0], b: parts[1] }) : parts[0]
  return tString('fileOperations.transferDialog.titleWithCounts', { verb: operationType, phrase })
}

/**
 * A host dialog's `containerStyle` while the clash prompt (`TransferConflictDialog.svelte`)
 * is its body: as wide as the prompt's button grid asks (a label never wraps, so a long
 * translation widens the dialog), at least `floorPx`, and inside the window. Only the
 * grid sets that width; the prompt's text blocks are `contain: inline-size`.
 */
export function conflictDialogWidthStyle(floorPx: number): string {
  return `width: max-content; min-width: ${String(floorPx)}px; max-width: calc(100vw - 2 * var(--spacing-xl))`
}

/**
 * The title over a conflict prompt: a clash heads as a name that exists, a name
 * the destination refused (`refusedName`, `refused_name.rs`) as what it refused.
 * Shared by the progress dialog and the standalone prompt, which ask the same
 * question.
 */
export function conflictTitle(event: Pick<WriteConflictEvent, 'refusedName'>): string {
  switch (event.refusedName) {
    case 'tooLong':
      return tString('fileOperations.transferProgress.titleRefusedNameTooLong')
    case 'notAllowed':
      return tString('fileOperations.transferProgress.titleRefusedNameNotAllowed')
    default:
      return tString('fileOperations.transferProgress.titleConflict')
  }
}

/**
 * The folder a file sits in, for a dialog that has named the file and now has
 * to say WHICH one it means. A conflict prompt showing a bare `f001` is
 * ambiguous the moment two folders hold that name, and a copy of a deep tree is
 * exactly where that happens.
 *
 * `null` when the path isn't one we can safely take a parent of (relative, or
 * `~`-rooted). Backend paths are absolute or virtual-volume URLs, so that is a
 * bug elsewhere rather than something a dialog should render an error about:
 * the caller falls back to showing the name alone.
 */
export function containingFolder(path: string): string | null {
  try {
    return parentOf(toCanonical(path, ''))
  } catch {
    return null
  }
}

/**
 * Extracts the folder name from a full path.
 * Handles root paths, trailing slashes, and GVFS SMB share directories.
 * @param path - Full path like "/Users/test_user_14/Documents"
 * @returns The last path component, like "Documents"
 */
export function getFolderName(path: string): string {
  if (path === '/') return '/'
  // eslint-disable-next-line cmdr/no-raw-path-arithmetic -- a label: a root's trailing slash goes so its own name shows (`C:/` reads `C:`)
  const normalized = path.endsWith('/') ? path.slice(0, -1) : path
  const parts = normalized.split('/')
  const last = parts[parts.length - 1] || '/'
  // GVFS SMB share directories: extract just the share name
  const smbMatch = last.match(/^smb-share:.*share=([^,]+)/)
  if (smbMatch) return smbMatch[1]
  return last
}

/**
 * {@link getFolderName} as a person reads it (an escape as U+FFFD, `#lib/path/escape`): for a
 * label only. A prefill or a default leaf keeps `getFolderName`, the row's own spelling.
 */
export function shownFolderName(path: string): string {
  return shownName(getFolderName(path))
}

/**
 * Derives the user-facing label for one side of the transfer direction header.
 *
 * Normally the basename is the right thing to show ("photos" for
 * `/mtp-20-5/65538/photos`). But at a volume root the last path segment isn't a
 * user-meaningful name — for an MTP storage root the basename is the raw storage
 * id (`65538` = 0x10002), which surfaced as "65538 <- cmdr" in the header. When
 * the path IS the volume root (or empty / "/"), fall back to the volume's
 * display name (like "Virtual Pixel 9 - SD Card"). A missing display name falls
 * back to the basename so the label never blanks.
 *
 * @param path - The folder path for this side (source or destination)
 * @param volumeRootPath - The root path of the volume this folder lives on
 * @param volumeDisplayName - The volume's display name from the volume store
 */
export function deriveTransferLabel(path: string, volumeRootPath: string, volumeDisplayName: string): string {
  // eslint-disable-next-line cmdr/no-raw-path-arithmetic -- both sides trimmed alike, so `C:/` and `//server/share/` compare as their roots
  const normPath = path.endsWith('/') && path !== '/' ? path.slice(0, -1) : path
  // eslint-disable-next-line cmdr/no-raw-path-arithmetic -- both sides trimmed alike, so `C:/` and `//server/share/` compare as their roots
  const normRoot = volumeRootPath.endsWith('/') && volumeRootPath !== '/' ? volumeRootPath.slice(0, -1) : volumeRootPath
  const atRoot = normPath === '' || normPath === '/' || normPath === normRoot
  if (atRoot && volumeDisplayName !== '') {
    return volumeDisplayName
  }
  return shownFolderName(path)
}

/**
 * Converts frontend indices to backend indices.
 *
 * When a directory listing has a parent entry ("..") shown at index 0,
 * the frontend indices are offset by 1 from the backend indices.
 * This function adjusts for that offset and filters out invalid indices.
 *
 * @example
 * // With hasParent=true, frontend [1,2,3] becomes backend [0,1,2]
 * toBackendIndices([1, 2, 3], true) // => [0, 1, 2]
 *
 * // With hasParent=false, indices pass through unchanged
 * toBackendIndices([0, 1, 2], false) // => [0, 1, 2]
 *
 * // Index 0 with hasParent=true is filtered (it's the ".." entry)
 * toBackendIndices([0, 1, 2], true) // => [0, 1]
 */
export function toBackendIndices(frontendIndices: number[], hasParent: boolean): number[] {
  return frontendIndices.map((i) => (hasParent ? i - 1 : i)).filter((i) => i >= 0)
}

/**
 * Converts a frontend cursor index to a backend index.
 *
 * Returns null if the cursor is on the ".." entry (index 0 when hasParent=true)
 * or if the index is invalid.
 *
 * @example
 * toBackendCursorIndex(5, true)  // => 4 (adjusted for ".." entry)
 * toBackendCursorIndex(5, false) // => 5 (no adjustment needed)
 * toBackendCursorIndex(0, true)  // => null (cursor on ".." entry)
 * toBackendCursorIndex(-1, false) // => null (invalid index)
 */
export function toBackendCursorIndex(frontendIndex: number, hasParent: boolean): number | null {
  if (frontendIndex < 0) return null
  if (hasParent && frontendIndex === 0) return null // ".." entry
  return hasParent ? frontendIndex - 1 : frontendIndex
}

/**
 * The backend rows a press acts on: the selection, else the cursor row (none on
 * the `..` row). Row numbers in the pane's applied revision, so they reach the
 * backend only through the revision-checked `getSelectionSnapshot` /
 * `getSelectionEntries`, with that revision.
 */
export function toBackendSelectionOrCursor(
  selectedIndices: number[],
  cursorIndex: number,
  hasParent: boolean,
): number[] {
  if (selectedIndices.length > 0) return toBackendIndices(selectedIndices, hasParent)
  const cursor = toBackendCursorIndex(cursorIndex, hasParent)
  return cursor === null ? [] : [cursor]
}

/**
 * On Windows a POSIX `/Users/x` is a drive's or share's own (`wire_path::anchored` reads it
 * as `C:/Users/x` on `C:/`), already volume-relative: collapsed, it copied into the root.
 */
function isPosixOnADrive(fullPath: string, volumePath: string): boolean {
  const rootKind = parsePath(volumePath)?.kind
  return (rootKind === 'drive' || rootKind === 'unc') && fullPath.startsWith('/') && !fullPath.startsWith('//')
}

/**
 * Strips the volume prefix to get a volume-relative path: a `/`-prefixed string, which
 * is what the destination box's absolute-path check demands, a drive or share path off
 * the volume kept whole (the backend refuses it as another volume's), or `''` for a path
 * with no spelling on this volume, which the box refuses as empty.
 *
 * ❗ **Trim the volume root's trailing slash before slicing.** A remote volume is
 * rooted at `<prefix><server-side root>`, so one rooted at `/` (the DEFAULT for
 * SFTP, WebDAV, and ADB) really does spell itself `sftp://test_user_1@testnas.local:22/`.
 * Slicing by raw length then eats the separator and yields `home/test_user_1/…`, which
 * `validateDirectoryPath` rejects and `handleConfirm` refuses to act on, so the
 * Copy button does nothing at all. A volume rooted at a subfolder has no trailing
 * slash and never showed the bug, which is how it read as intermittent.
 *
 * Membership is `isPathOnVolume`, i.e. by whole components, so a sibling root can't
 * borrow this one's prefix and hand back `-1/photos`.
 */
export function toVolumeRelativePath(fullPath: string, volumePath: string): string {
  if (volumePath === '/') return fullPath
  // eslint-disable-next-line cmdr/no-raw-path-arithmetic -- a root's trailing slash is trimmed so the volume-relative rest keeps its leading `/` (`C:/Users` → `/Users`)
  const root = volumePath.endsWith('/') ? volumePath.slice(0, -1) : volumePath
  if (isPathOnVolume(fullPath, root)) return fullPath.slice(root.length) || '/'
  // A drive or share path names its own root, so off this volume it stays whole and the
  // backend refuses it as another volume's (#1384: collapsed to `/`, a share folder read as
  // the boot drive's root, `C:/`).
  const kind = parsePath(fullPath)?.kind
  if (kind === 'drive' || kind === 'unc') return fullPath
  if (isPosixOnADrive(fullPath, volumePath)) return fullPath
  // A non-local volume whose caller already spelled the path volume-relative
  // ("/DCIM" against "mtp://device/storage"). Another volume's URL is not ours,
  // and echoing it into the box would just fail the absolute-path check.
  if (root.includes('://') && fullPath.startsWith('/') && !fullPath.includes('://')) return fullPath
  // Any other path off this volume (a POSIX `/Users/x` against `/Volumes/USB`, another
  // volume's URL) has NO spelling here: `/` would read as this volume's root, and the
  // whole path as a folder below it (`anchor_at_root` hangs a POSIX path off the root).
  // Both put the copy in the wrong folder, so the box stays empty and refuses to confirm.
  return ''
}

/**
 * The inverse of `toVolumeRelativePath`: the path box's volume-relative spelling
 * rooted at its volume, so it compares against the panes' own paths. Mirrors the
 * backend's `cmdr_fs::volume::root_anchored`, which is what the transfer itself
 * does with it: a path already on the volume (the box holding an absolute
 * `/Volumes/Stick/photos`) passes through, anything else joins under the root.
 */
export function anchorOnVolume(path: string, volumePath: string): string {
  const root = volumePath.length > 1 ? volumePath.replace(/\/+$/, '') : volumePath
  if (root === '/' || isPathOnVolume(path, root)) return path
  if (path === '' || path === '/') return root
  return `${root}/${path.replace(/^\/+/, '')}`
}

/**
 * Whether to show the "X will be written, source is Y" hardlink note in the
 * transfer dialog. A copy materializes every hardlink as a full independent
 * file, so the bytes written (`writeBytes`, the write footprint) exceed the
 * source's on-disk size (`dedupBytes`, the `du`-equivalent). We surface the
 * gap so the headline size doesn't look wrong against Finder's number.
 *
 * Copy-only: a same-filesystem move renames in place and writes nothing, and
 * the dialog can't know source/dest filesystem-sameness upfront — so we never
 * show a potentially-wrong note for a move. Gated on a completed scan with a
 * real gap (`0 < dedupBytes < writeBytes`); equal values mean no hardlinks.
 */
export function shouldShowHardlinkNote(args: {
  operationType: TransferOperationType
  scanComplete: boolean
  writeBytes: number
  dedupBytes: number
}): boolean {
  const { operationType, scanComplete, writeBytes, dedupBytes } = args
  return operationType === 'copy' && scanComplete && dedupBytes > 0 && dedupBytes < writeBytes
}

/** The i18n key for the transfer dialog's primary confirm button, per mode. */
export function confirmLabelKey(operationType: TransferOperationType): MessageKey {
  if (operationType === 'copy') return 'fileOperations.transferDialog.confirmCopy'
  if (operationType === 'compress') return 'fileOperations.transferDialog.confirmCompress'
  return 'fileOperations.transferDialog.confirmMove'
}

/** Copy and Move name a single destination item; batches target a folder. */
export function initialEditedPath(
  operationType: TransferOperationType,
  destinationPath: string,
  volumePath: string,
  sourcePaths: string[],
  sourceFolderPath: string,
  compressFormat: CompressFormat = 'zip',
): string {
  const singleTransfer = (operationType === 'copy' || operationType === 'move') && sourcePaths.length === 1
  const folder =
    singleTransfer && isPlainFilesystemPath(volumePath)
      ? destinationPath
      : toVolumeRelativePath(destinationPath, volumePath)
  // No place on the volume (`toVolumeRelativePath`): an empty box, never a leaf at its root.
  if (folder === '' || (operationType !== 'compress' && !singleTransfer)) return folder
  const name = singleTransfer
    ? getFolderName(sourcePaths[0])
    : suggestCompressArchiveName(sourcePaths, sourceFolderPath, compressFormat)
  const base = folder === '/' ? '' : folder.replace(/\/+$/, '')
  return `${base}/${name}`
}

/**
 * The address the destination box means. The box holds SHOWN text (`withoutEscapes` of
 * the address it was set from), so an escaped name reads as U+FFFD there; this maps the
 * typed text back, against `references`: the address the box was last set from, then the
 * source paths.
 *
 * Walking components from the root, each typed component equal to the shown form of a
 * reference's component at the same position (the prefix so far matching that same
 * reference) takes the reference's own component, up to the first that differs; the
 * longest such prefix wins, the earlier reference on a tie. The rest stays as typed, U+FFFD
 * included (rename's rule). A typed LEAF equal to the shown form of a reference's own leaf
 * takes that leaf, so a retargeted folder keeps the file's name (`caf\xe9.txt` never lands
 * as `caf\u{FFFD}.txt`). With no escape in any reference this is the identity.
 */
export function addressOfShownPath(typed: string, references: readonly string[]): string {
  const typedParts = typed.split('/')
  let best: string[] = []
  for (const reference of references) {
    const parts = reference.split('/')
    let matched = 0
    while (
      matched < typedParts.length &&
      matched < parts.length &&
      typedParts[matched] === withoutEscapes(parts[matched])
    ) {
      matched++
    }
    if (matched > best.length) best = parts.slice(0, matched)
  }
  const result = [...best, ...typedParts.slice(best.length)]
  const last = result.length - 1
  if (last >= best.length) {
    const leaf = typedParts[last]
    const own = references
      .map((reference) => reference.split('/').at(-1) ?? '')
      .find((name) => name !== '' && withoutEscapes(name) === leaf)
    if (own !== undefined) result[last] = own
  }
  return result.join('/')
}

/** `folder` + `/` + `leaf`, with no doubled slash at the root or after a trailing one. */
export function joinPathLeaf(folder: string, leaf: string): string {
  const base = folder.replace(/\/+$/, '')
  return `${base}/${leaf}`
}

/**
 * The rename-mode path box split back into the folder the source moves into and
 * the name it lands under. Everything after the last slash is the name, so a
 * trailing slash (the user deleted the name) gives an empty one for validation
 * to refuse, ❌ never the folder's own name one level up.
 */
export function splitPathLeaf(path: string): { folder: string; leaf: string } {
  // eslint-disable-next-line cmdr/no-raw-path-arithmetic -- the path box holds a volume-relative path, `/`-led on every volume
  const slash = path.lastIndexOf('/')
  if (slash === -1) return { folder: '/', leaf: path }
  const folder = path.slice(0, slash).replace(/\/+$/, '')
  return { folder: folder === '' ? '/' : folder, leaf: path.slice(slash + 1) }
}

/**
 * Split a complete transfer target, resolving relative paths against the source folder.
 * A trailing slash means "into this folder": the item keeps `intoFolderName` (its own name),
 * so a pasted folder path never turns into the item's new name.
 */
export function resolveTransferFilename(
  path: string,
  sourceFolder: string,
  homePath = '',
  intoFolderName?: string,
): { parent: string; name: string } | null {
  // On Windows a typed `\` separates too (`C:\Users\`); elsewhere it's a name character.
  const trimmed = typedSeparators(path.trim())
  const entered = trimmed.endsWith('/') && intoFolderName ? `${trimmed}${intoFolderName}` : trimmed
  const leaf = entered.split('/').at(-1)
  if (!leaf || leaf === '.' || leaf === '..' || entered === '~') return null
  return splitNormalizedPath(toAbsoluteTarget(entered, sourceFolder, homePath))
}

/**
 * `~/` expands from home; a local app path (`/…`, and on Windows `C:/…` or `//server/share/…`)
 * or a volume-relative `/…` stands; anything else resolves from the source folder, its LEADING
 * `.` and `..` stepping up from that folder by text, clamped at its root, the way the pane's `..`
 * row does. Every later `..` stays in the text: across a symlink the OS reads `x/link/../y` as
 * the link target's sibling, so only the backend, asking the volume, says where it lands
 * (`commands/wire_path.rs::destination`).
 */
function toAbsoluteTarget(entered: string, sourceFolder: string, homePath: string): string {
  const expanded = entered.startsWith('~/') && homePath ? joinPath(homePath, entered.slice(2)) : entered
  if (expanded.startsWith('/') || isLocalPath(expanded)) return expanded
  const names = expanded.split('/')
  let folder = sourceFolder
  while (names.length > 1 && (names[0] === '.' || names[0] === '..' || names[0] === '')) {
    if (names.shift() === '..') folder = folderAbove(folder)
  }
  return joinPath(folder, names.join('/'))
}

/** The folder holding `folder` by text, or `folder` itself at its root. */
function folderAbove(folder: string): string {
  const volumeRelative = folder.startsWith('/') && !folder.startsWith('//')
  const parsed = parsePath(folder) ?? (volumeRelative ? parsePath(folder, 'posix') : null)
  if (parsed?.root == null || parsed.names === null || parsed.names.length === 0) return folder
  return parsed.root + parsed.names.slice(0, -1).join('/')
}

/**
 * Drop empty and `.` names and split off the leaf, keeping each `..` for the backend to resolve
 * (see `toAbsoluteTarget`). The root survives: `C:/`, `//nas/share/`, or `/`. A volume-relative
 * `/…` on Windows (`/DCIM` on a phone) splits on its own `/`; `//nas` without a share names no
 * folder at all.
 */
function splitNormalizedPath(absolute: string): { parent: string; name: string } | null {
  const volumeRelative = absolute.startsWith('/') && !absolute.startsWith('//')
  const parsed = parsePath(absolute) ?? (volumeRelative ? parsePath(absolute, 'posix') : null)
  if (parsed?.root == null || parsed.names === null) return null
  // The root's own spelling is the grammar's (`c:` → `C:/`); the names after it are as typed.
  const names = absolute
    .slice(Math.min(parsed.root.length, absolute.length))
    .split('/')
    .filter((name) => name !== '' && name !== '.')
  const name = names.pop()
  return name && name !== '..' ? { parent: parsed.root + names.join('/'), name } : null
}

/** Keep the target folder when switching between folder and filename modes. */
export function editedPathAfterOperationChange(args: {
  operationType: TransferOperationType
  nextOperationType: TransferOperationType
  editedPath: string
  targetParent?: string
  volumePath: string
  sourcePaths: string[]
  sourceFolderPath: string
  /** The archive format a Compress target is suggested in; zip when omitted. */
  compressFormat?: CompressFormat
}): string {
  const { operationType, nextOperationType, editedPath, targetParent, volumePath, sourcePaths, sourceFolderPath } = args
  if (sourcePaths.length === 1 && operationType !== 'compress' && nextOperationType !== 'compress') return editedPath
  let folder =
    targetParent ?? (operationType === 'compress' ? (containingFolder(editedPath) ?? editedPath) : editedPath)
  if (volumePath !== '/' && isPlainFilesystemPath(volumePath) && !isPathOnVolume(folder, volumePath)) {
    folder = `${volumePath.replace(/\/+$/, '')}/${folder.replace(/^\/+/, '')}`
  }
  return initialEditedPath(nextOperationType, folder, volumePath, sourcePaths, sourceFolderPath, args.compressFormat)
}

/**
 * The volume picker's rows: the pickable volumes, plus the one the destination resolved to
 * when it isn't among them, so the picker names where the copy goes. A share's row (`network`
 * category, a mapped drive or a macOS share) isn't pickable but can be the target, and a share
 * nobody mapped has no row at all: it reads as its root (`//localhost/C$`). Without this the
 * picker read "Choose…" while the copy went to the share (#1384).
 */
export function volumePickerItems(
  pickable: readonly VolumeInfo[],
  all: readonly VolumeInfo[],
  target: { volumeId: string; path: string },
): { value: string; label: string }[] {
  const items = pickable.map((v) => ({ value: v.id, label: v.name }))
  if (items.some((item) => item.value === target.volumeId)) return items
  const row = all.find((v) => v.id === target.volumeId)
  const root = rootOf(target.path)
  const label = row?.name ?? (root !== null && root !== '/' ? root.replace(/\/+$/, '') : null)
  return label === null ? items : [...items, { value: target.volumeId, label }]
}
