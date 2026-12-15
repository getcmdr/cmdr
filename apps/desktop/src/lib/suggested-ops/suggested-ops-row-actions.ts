/**
 * What the AI suggestions list does with a row's file (#1929): Enter or a double-click reveals it
 * in a pane (closing the dialog, decided by David, 2026-12-11), F3 views it, F4 edits it, and ⇧⏎
 * opens it in its default app, the same as in the panes. Space ticks or unticks the row.
 *
 * - **Keys come from the shortcuts system** (`eventMatchesCommand` against the panes' own
 *   commands), ❌ never raw key checks, so a rebind applies here too. The pane commands act on the
 *   pane cursor, so the actions call the path-based helpers instead.
 * - **A gone file opens nothing**: a toast says it's gone (`suggestedOps.rowGone`).
 * - The place memory (`suggested-ops-place.svelte.ts`) is what makes the closing reveal cheap:
 *   reopening lands on the same row.
 */

import { eventMatchesCommand } from '#lib/shortcuts/index.js'
import { openFileViewer } from '#lib/file-viewer/open-viewer.js'
import { openInEditorOrExplain } from '#lib/file-explorer/pane/opening/editor-open.js'
import { openWithDefaultAppOrExplain } from '#lib/file-explorer/pane/opening/default-app-open.js'
import { addToast } from '#lib/ui/toast/index.js'
import { tString } from '#lib/intl/messages.svelte.js'
import type { SuggestedGroupView, SuggestedOpView } from '#lib/tauri-commands/index.js'
import { closeSuggestedOps, isOpMissing } from './suggested-ops-trigger.svelte'
import { fileName } from './suggested-ops-copy'

/** What a row action does with the row's file. */
export type RowAction = 'reveal' | 'view' | 'edit' | 'openInApp'

/** Shows a path in a pane, handed down from the main window (the same reveal as Ask Cmdr's tool lines). */
export type RevealSuggestedPath = (target: { path: string; kind: 'file' | 'folder' }) => Promise<void>

/** The row a key or a double-click acts on. */
export interface RowActionTarget {
  group: SuggestedGroupView
  op: SuggestedOpView
  revealPath: RevealSuggestedPath
}

/** The action a key means in the list, `'toggle'` for the include box, or `null` for a key that isn't the list's. */
export function rowActionForKey(event: KeyboardEvent): RowAction | 'toggle' | null {
  if (eventMatchesCommand(event, 'nav.open')) return 'reveal'
  if (eventMatchesCommand(event, 'file.view')) return 'view'
  if (eventMatchesCommand(event, 'file.edit')) return 'edit'
  if (eventMatchesCommand(event, 'nav.openInDefaultApp')) return 'openInApp'
  if (eventMatchesCommand(event, 'selection.toggle')) return 'toggle'
  return null
}

/** Runs `action` on the row's file. Never throws: the callers are key and click handlers. */
export async function runRowAction(action: RowAction, { group, op, revealPath }: RowActionTarget): Promise<void> {
  const path = op.sourcePath
  if (isOpMissing(group.groupId, op)) {
    addToast(tString('suggestedOps.rowGone', { name: fileName(path) }), { level: 'info' })
    return
  }
  const volumeId = group.sourceVolumeId
  switch (action) {
    case 'reveal':
      closeSuggestedOps()
      await revealPath({ path, kind: 'file' })
      return
    case 'view':
      await openFileViewer(path, volumeId)
      return
    case 'edit':
      await openInEditorOrExplain(volumeId, path)
      return
    case 'openInApp':
      // The opener reads the row's path, its name for the toast, and whether it's a folder: a
      // suggestion's ops are files, and a folder opens in Finder either way.
      await openWithDefaultAppOrExplain(volumeId, { path, name: fileName(path), isDirectory: false })
      return
  }
}
