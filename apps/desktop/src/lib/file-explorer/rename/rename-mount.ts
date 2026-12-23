import type { RenameTarget } from './rename-state.svelte'

/** A drawn list row, as `FullList` / `BriefList` hold it. */
export interface RenameEditorRow {
  file: { path: string }
  globalIndex: number
}

/**
 * The index of the one drawn row the inline rename editor mounts on, or `undefined`
 * when none is. The caller gates on `renameState.active`; both views share this so they
 * can't drift.
 *
 * Identity is by PATH: the editor follows its file when a watcher diff inserts or
 * removes OTHER rows (which shifts every row's index but not its path), and never
 * renders on a different file that slid into the target's old index. A diff that changes
 * the TARGET's own path (external rename/delete) is a removal handled by the
 * diff-cancel in `listing-diff-sync`, not a follow.
 *
 * Two rows can share the path (`createRowKeys` in `views/file-list-utils.ts`). Then it's the
 * one under the cursor, where a rename starts; mounted on both, each lost its name and the
 * field sat on the wrong one.
 */
export function renameEditorRow(
  target: RenameTarget | null | undefined,
  rows: Iterable<RenameEditorRow>,
  cursorIndex: number,
): number | undefined {
  if (!target) return undefined
  let found: number | undefined
  for (const { file, globalIndex } of rows) {
    if (file.path !== target.path) continue
    if (globalIndex === cursorIndex) return globalIndex
    found ??= globalIndex
  }
  return found
}
