/**
 * Utility functions for the delete confirmation dialog.
 * No Svelte reactivity, no side effects. User-facing copy resolves through the
 * i18n catalog (`fileOperations.delete.*`) via `tString`; called in plain `.ts`
 * these are snapshots at call time, which is right for a transient dialog.
 */

import { tString } from '#lib/intl/messages.svelte.js'
import { normalizePath } from '#lib/path/grammar.js'
import type { MessageKey } from '#lib/intl/keys.gen.js'
import { formatInteger } from '#lib/intl/number-format.js'
import type { BlockedDeleteSource, FolderWriteBlock } from '#lib/ipc/bindings.js'
import type { UnwritableSelection } from '../transfer/folders-not-writable-message'
import type { S3BucketVersioning } from '#lib/tauri-commands/index.js'

/**
 * The note for a delete from an S3 bucket that keeps versions, or `null` for no
 * note: versioning off, or a state nobody could tell us (`null`). Suspended has
 * its own words, since only the versions made while it was on stay for sure.
 */
export function bucketVersionsNoteKey(state: S3BucketVersioning | null): MessageKey | null {
  switch (state) {
    case 'enabled':
      return 'fileOperations.delete.s3VersionsKeptEnabled'
    case 'suspended':
      return 'fileOperations.delete.s3VersionsKeptSuspended'
    case 'off':
    case null:
      return null
  }
}

/** Minimal item info needed by DeleteDialog for display.
 *  Group A wire-format: IPC sends `null` for absent FileEntry fields, not `undefined`.
 *  Accept both so the constructed item shape matches whatever the caller passes through. */
export interface DeleteSourceItem {
  name: string
  size?: number | null
  isDirectory: boolean
  isSymlink: boolean
  recursiveSize?: number | null
  /** Whether `recursiveSize` is the drive index's exact total (`true`) or only a
   *  lower bound (`false`, a subtree not fully counted yet). The row renders the
   *  listing's `≥` for a lower bound. Absent ⇒ exact, as in the listing. */
  recursiveSizeComplete?: boolean | null
  recursiveFileCount?: number | null
}

/**
 * How much of a selection is online-only cloud content, which is the only thing
 * the two warning banners differ on: `'mixed'` can suggest deselecting the
 * online-only items, `'all'` can't, because that would leave nothing selected.
 *
 * `null` means no online-only content is in play, and nothing about it is said.
 * Decided in Rust (`crates/cmdr-operations/src/delete/cloud_trash.rs`'s `TrashRouting`);
 * ❌ don't re-derive it here.
 */
export type CloudOnlineOnlyExtent = 'all' | 'mixed'

/**
 * Whether the delete removes `item` as a folder, with everything in it. A link counts as a
 * file, even one to a folder (a junction): only the link goes, and the scan's count line
 * counts it as one file, so the title and the row say the same (#1432).
 */
export function deletesAsFolder(item: DeleteSourceItem): boolean {
  return item.isDirectory && !item.isSymlink
}

/**
 * What the delete dialog shows about the items a delete acts on: the first few whole, plus
 * counts over all of them. The dialog never holds every item: on 200,000 selected rows that
 * was 200,000 entries read and shipped to list 10 (#1965). What the delete ACTS on is the
 * separate `sourcePaths`, every path, which these counts describe.
 */
export interface DeleteItems {
  /** The first items, whole, aligned with the start of `sourcePaths`: at most `MAX_VISIBLE_ITEMS`. */
  preview: DeleteSourceItem[]
  /** Items the delete removes as one item: files, and links (even to a folder). */
  fileCount: number
  /** Items it removes as a folder with everything in it (`deletesAsFolder`). */
  folderCount: number
  /** How many items are links. */
  symlinkCount: number
}

/** Every item the delete acts on, from its counts. */
export function deleteItemCount(items: DeleteItems): number {
  return items.fileCount + items.folderCount
}

/** `DeleteItems` from a list already in memory (a search-results snapshot, a test). */
export function summarizeDeleteItems(items: DeleteSourceItem[]): DeleteItems {
  const folderCount = items.filter(deletesAsFolder).length
  return {
    preview: items.slice(0, MAX_VISIBLE_ITEMS),
    fileCount: items.length - folderCount,
    folderCount,
    symlinkCount: countSymlinks(items),
  }
}

/**
 * Generates the dialog title based on the selection source and item counts.
 *
 * Selected items:  "Delete 3 selected files and 1 folder"
 * Cursor item:     "Delete 1 file under cursor" / "Delete 1 folder under cursor"
 */
export function generateDeleteTitle(
  { fileCount, folderCount }: DeleteItems,
  isFromCursor: boolean,
  nothingSelected = false,
): string {
  if (isFromCursor) {
    if (folderCount > 0) return tString('fileOperations.delete.titleCursorFolder')
    return tString('fileOperations.delete.titleCursorFile')
  }

  const parts: string[] = []
  if (fileCount > 0) {
    const key = nothingSelected ? 'fileOperations.delete.filesPart' : 'fileOperations.delete.selectedFilesPart'
    parts.push(tString(key, { countText: formatInteger(fileCount), count: fileCount }))
  }
  if (folderCount > 0) {
    parts.push(
      tString('fileOperations.delete.foldersPart', { countText: formatInteger(folderCount), count: folderCount }),
    )
  }
  if (parts.length === 0) return tString('fileOperations.delete.titleFallback')
  const phrase = parts.length === 2 ? tString('fileOperations.shared.andJoin', { a: parts[0], b: parts[1] }) : parts[0]
  return tString('fileOperations.delete.titleSelected', { phrase })
}

/** What a permanent delete can't take, and what's left of the selection without it. */
export interface BlockedDelete {
  /** What the refusal says (`foldersNotWritableMessage`). */
  selection: UnwritableSelection
  /** The first blocked item, for the file manager: one with another user's folder if there is one, else a
   *  read-only one, else what wears the lock. */
  showPath: string
  /** Every other selected path, or empty when none is left or an answer names no selected path. */
  others: string[]
}

/** The walk's answer over the selection, or `null` when everything can go. */
export function blockedDelete(blocked: readonly BlockedDeleteSource[], sourcePaths: string[]): BlockedDelete | null {
  if (blocked.length === 0) return null
  const of = (kind: FolderWriteBlock) => blocked.filter(({ block }) => block === kind)
  const [foreign, readOnly, locked] = [of('ownedByAnotherUser'), of('readOnly'), of('locked')]
  const [{ path, lock }] = [...foreign, ...readOnly, ...locked]
  // The backend spells a path without the trailing separator a folder's can carry here.
  const blockedPaths = new Set(blocked.map((one) => comparablePath(one.path)))
  const others = sourcePaths.filter((source) => !blockedPaths.has(comparablePath(source)))
  return {
    selection: {
      path,
      itemCount: sourcePaths.length,
      ownedByAnotherUser: foreign.length,
      readOnly: readOnly.length,
      locked: locked.length,
      named: blocked,
    },
    showPath: lock ?? path,
    // ❗ Every blocked item has to be found among the paths: one that isn't would be deleted as "the others".
    others: others.length === sourcePaths.length - blocked.length ? others : [],
  }
}

/** `path` in its one spelling, for comparing only. Only a local walk names blocked items, so both sides are local paths. */
function comparablePath(path: string): string {
  return normalizePath(path) ?? path
}

/** What a screen reader reads on opening: the lines the dialog shows, by element ID. Each
 *  exists only while it shows, so pass its own condition, ❌ never `isPermanent`. A refusal replaces
 *  everything else. */
export function describedByIds(shown: {
  refusal: boolean
  inArchive: boolean
  warning: boolean
  hiddenLinks: boolean
}): string | undefined {
  if (shown.refusal) return 'delete-refusal-text'
  const ids = [
    shown.inArchive ? 'delete-in-archive-text' : null,
    shown.warning ? 'delete-warning-text' : null,
    shown.hiddenLinks ? 'delete-hidden-links-text' : null,
  ]
  return ids.filter((id) => id !== null).join(' ') || undefined
}

/**
 * Abbreviates a path by replacing the user's home directory with ~.
 * Uses the /Users/<username> pattern (macOS convention).
 */
export function abbreviatePath(path: string): string {
  const userMatch = path.match(/^(\/Users\/[^/]+)(.*)$/)
  if (userMatch) {
    return '~' + userMatch[2]
  }
  return path
}

/** Counts how many items in the list are symlinks. */
export function countSymlinks(items: DeleteSourceItem[]): number {
  return items.filter((i) => i.isSymlink).length
}

/**
 * Generates the symlink notice text, or null if there are no symlinks.
 *
 * - Single symlink: "This item is a symlink. Only the link will be deleted, not its target."
 * - Multiple: "Your selection includes N symlinks. Only the links themselves will be deleted, not their targets."
 *
 * On Windows both read "link": a junction and a symlink look the same in the listing (#1432).
 */
export function getSymlinkNotice(items: DeleteItems): string | null {
  const count = items.symlinkCount
  if (count === 0) return null
  if (count === 1 && deleteItemCount(items) === 1) {
    return tString('fileOperations.delete.symlinkNoticeSingle')
  }
  return tString('fileOperations.delete.symlinkNoticeMany', { countText: formatInteger(count), count })
}

/** Max items to show in the scrollable file list before overflow. */
export const MAX_VISIBLE_ITEMS = 10
