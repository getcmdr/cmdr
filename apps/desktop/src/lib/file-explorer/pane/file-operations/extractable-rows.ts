/**
 * The archives among the rows a transfer press picked, for the dialog's Extract mode. The rule is
 * `opening/extractable-archives.ts`; this feeds it paths, which is all the builders in
 * `transfer-operations.ts` have. Names come first: a press with no archive among it, nearly every one,
 * costs no extra round trip and no per-row work beyond reading each name's ending.
 */

import type { ExtractableRows } from '#lib/file-operations/transfer/extract-types.js'
import { lastName } from '#lib/path/grammar.js'
import { extractSelection } from '../opening/extractable-archives'
import { hasSupportedArchiveExtension } from '../volume/archive-paths'
import { isConfirmedSfxArchive } from '../volume/confirmed-sfx-archives.svelte'

/** Whether the row at `position` in the picked paths is a folder. */
type IsFolder = (position: number) => boolean

function nameOf(path: string): string {
  return lastName(path) || path
}

/** The archives among `paths`, or `undefined` when there are none. */
export function extractableAmong(paths: readonly string[], isFolder: IsFolder): ExtractableRows | undefined {
  if (!paths.some((path) => namesArchive(path))) return undefined
  const { archives, skipped } = extractSelection(
    paths.map((path, position) => {
      const name = nameOf(path)
      const isDirectory = isFolder(position)
      return { path, name, isDirectory, isArchive: !isDirectory && hasSupportedArchiveExtension(name) }
    }),
  )
  if (archives.length === 0) return undefined
  return { archives: archives.map(({ path, name }) => ({ path, name })), skipped }
}

function namesArchive(path: string): boolean {
  return hasSupportedArchiveExtension(nameOf(path)) || isConfirmedSfxArchive(path)
}

/**
 * {@link extractableAmong} for a pane's snapshot, which counts folders without saying which rows they
 * are. `foldersAmong` answers the paths of the folders at the given positions; it's asked only when a
 * row is named like an archive and the pick holds a folder. ❗ Any other row counts as a file here,
 * which the rule skips the same way.
 */
export async function extractableRows(
  picked: { paths: readonly string[]; folderCount: number },
  foldersAmong: (positions: number[]) => Promise<string[]>,
): Promise<ExtractableRows | undefined> {
  const { paths, folderCount } = picked
  const named = paths.flatMap((path, position) => (namesArchive(path) ? [position] : []))
  if (named.length === 0) return undefined
  const folders = new Set(folderCount > 0 ? await foldersAmong(named) : [])
  return extractableAmong(paths, (position) => folders.has(paths[position]))
}
