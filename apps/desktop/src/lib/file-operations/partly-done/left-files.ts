/**
 * The files a copy or move left behind, as the summary and the operation log list them: by reason,
 * then by folder. Pure, so what's on screen is pinned without rendering.
 *
 * The backend caps the list at 500 items and counts every file per reason, so a reason says its
 * whole count and ends in "and 138 more files" where the list ran out.
 */

import type { LoggedNotTransferred, NotTransferred, NotTransferredReason } from '#lib/ipc/bindings.js'
import { joinPath, parentOrRoot, lastName, pathRelativeTo } from '#lib/path/grammar.js'

/** One item that stayed. */
export interface LeftFile {
  path: string
  isFolder: boolean
  /** How many files it is; for a folder nobody could count, only what's known. */
  files: number
  /** Nobody knows what the folder holds. */
  holdsUncounted: boolean
  reason: NotTransferredReason
}

/** What one operation left behind, from its event, its queue row, or the operation log. */
export interface LeftFiles {
  files: number
  items: LeftFile[]
  /** Every file, the ones `items` has no room for included. */
  reasons: { reason: NotTransferredReason; files: number }[]
}

/** The list off a finished operation's event, or off a row the queue keeps. */
export function leftFilesOf(list: NotTransferred): LeftFiles {
  return {
    files: list.files,
    items: list.items.map(({ kind, path, isFolder, files, holdsUncounted }) => ({
      path,
      isFolder,
      files,
      holdsUncounted,
      reason: kind,
    })),
    reasons: list.reasons ?? [],
  }
}

/** The list the operation log keeps, which has no count per reason: past its cap the rest are `other`. */
export function leftFilesInLog(list: LoggedNotTransferred): LeftFiles {
  const reasons: LeftFiles['reasons'] = []
  let listed = 0
  for (const { reason, files } of list.items) {
    listed += files
    const known = reasons.find((count) => count.reason === reason)
    if (known) known.files += files
    else reasons.push({ reason, files })
  }
  // With one reason, the ones past the cap are its own as far as anybody can tell.
  if (list.files > listed && reasons.length === 1) reasons[0].files = list.files
  else if (list.files > listed) addTo(reasons, 'other', list.files - listed)
  return { files: list.files, items: list.items, reasons }
}

function addTo(reasons: LeftFiles['reasons'], reason: NotTransferredReason, files: number): void {
  const known = reasons.find((count) => count.reason === reason)
  if (known) known.files += files
  else reasons.push({ reason, files })
}

export interface FileNode {
  kind: 'file' | 'folderLeft'
  id: string
  label: string
  path: string
  /** `null` where nobody counted, and on a single file. */
  files: number | null
}

export interface FolderNode {
  kind: 'folder'
  id: string
  label: string
  path: string
  files: number
  children: FileNode[]
}

export interface ReasonNode {
  kind: 'reason'
  id: string
  reason: NotTransferredReason
  files: number
  children: (FolderNode | FileNode)[]
  /** How many files the list has no room for. */
  more: number
}

/** The folder every item is in: what the labels leave out. */
function commonFolder(items: readonly LeftFile[]): string {
  let common = parentOrRoot(items[0].path)
  for (const { path } of items) {
    while (!holds(common, path)) {
      const above = parentOrRoot(common)
      if (above === common) return common
      common = above
    }
  }
  return common
}

function holds(folder: string, path: string): boolean {
  return pathRelativeTo(path, folder) !== null
}

function relative(path: string, folder: string): string {
  return pathRelativeTo(path, folder) ?? path
}

/** "february/IMG_1.raw", or the whole path where its folder has no name. */
function withFolder(path: string, topName: (folder: string) => string | null): string {
  const folder = parentOrRoot(path)
  const name = topName(folder) ?? lastName(folder)
  return name === '' ? path : joinPath(name, lastName(path))
}

/**
 * Groups what stayed by reason, then folder. A folder with one file in it is that file's own row
 * ("march/IMG_0413.raw"), so a list of strays stays short. An only item says its folder too, since no
 * other row does. `topName`: what a person calls a server's or phone's top folder, `null` for any other.
 */
export function groupLeftFiles(left: LeftFiles, topName: (folder: string) => string | null = () => null): ReasonNode[] {
  const only = left.items.length === 1 ? left.items[0].path : null
  const base = left.items.length > 0 ? commonFolder(left.items) : ''
  const labelIn = (path: string): string => (path === only ? withFolder(path, topName) : relative(path, base))
  return left.reasons.map(({ reason, files }) => {
    const items = left.items.filter((item) => item.reason === reason)
    const byFolder = new Map<string, LeftFile[]>()
    for (const item of items) {
      const folder = parentOrRoot(item.path)
      const known = byFolder.get(folder)
      if (known) known.push(item)
      else byFolder.set(folder, [item])
    }
    const children = [...byFolder].flatMap(([folder, inIt]): (FolderNode | FileNode)[] => {
      const label = folder === base ? '' : relative(folder, base)
      if (inIt.length === 1 || label === '') return inIt.map((item) => fileNode(item, labelIn(item.path)))
      return [
        {
          kind: 'folder',
          id: `${reason}:${folder}`,
          label,
          path: folder,
          files: inIt.reduce((sum, item) => sum + item.files, 0),
          children: inIt.map((item) => fileNode(item, lastName(item.path))),
        },
      ]
    })
    const listed = items.reduce((sum, item) => sum + item.files, 0)
    return { kind: 'reason', id: reason, reason, files, children, more: Math.max(0, files - listed) }
  })
}

function fileNode(item: LeftFile, label: string): FileNode {
  return {
    kind: item.isFolder ? 'folderLeft' : 'file',
    id: item.path,
    label,
    path: item.path,
    files: item.isFolder && !item.holdsUncounted ? item.files : null,
  }
}

/** Past this many rows the folders start shut, so every reason is in sight at once. */
export const OPEN_ROWS = 12

/** The folders and reasons that start shut. A reason with a long flat list starts shut only beside
 *  others, which it would push out of sight. */
export function startsShut(groups: readonly ReasonNode[]): Set<string> {
  const rows = groups.reduce(
    (sum, group) =>
      sum + 1 + group.children.reduce((n, child) => n + 1 + (child.kind === 'folder' ? child.children.length : 0), 0),
    0,
  )
  if (rows <= OPEN_ROWS) return new Set()
  const shut = new Set<string>()
  for (const group of groups) {
    if (groups.length > 1 && group.children.length > OPEN_ROWS) shut.add(group.id)
    for (const child of group.children) if (child.kind === 'folder') shut.add(child.id)
  }
  return shut
}

export type LeftRow =
  | { node: ReasonNode | FolderNode | FileNode; depth: number; parent: number | null; open: boolean | null }
  | { node: { kind: 'more'; id: string; files: number }; depth: number; parent: number; open: null }

/** The rows on screen, top to bottom, with the shut ones' children left out. */
export function visibleRows(groups: readonly ReasonNode[], shut: ReadonlySet<string>): LeftRow[] {
  const rows: LeftRow[] = []
  for (const group of groups) {
    const top = rows.length
    const open = !shut.has(group.id)
    rows.push({ node: group, depth: 0, parent: null, open: group.children.length + group.more > 0 ? open : null })
    if (!open) continue
    for (const child of group.children) {
      const at = rows.length
      const childOpen = child.kind === 'folder' ? !shut.has(child.id) : null
      rows.push({ node: child, depth: 1, parent: top, open: childOpen })
      if (child.kind !== 'folder' || !childOpen) continue
      for (const file of child.children) rows.push({ node: file, depth: 2, parent: at, open: null })
    }
    if (group.more > 0) {
      rows.push({
        node: { kind: 'more', id: `${group.id}:more`, files: group.more },
        depth: 1,
        parent: top,
        open: null,
      })
    }
  }
  return rows
}
