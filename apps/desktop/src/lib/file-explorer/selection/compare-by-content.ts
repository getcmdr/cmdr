/**
 * Compare by content (⇧F3), Total Commander's "Compare by content": the two selected files, else
 * the file under the cursor in each pane, side by side in a window of their own.
 *
 * What the panes show is read the same checked way every file command reads it (the selection
 * through `readPressedRows`, the cursor through `refreshCursorEntry`), so a watcher insert can't
 * swap in the neighbor. The pairing rule is `#lib/file-compare/compare-inputs.ts`'s; the window is
 * `#lib/file-compare/open-compare.ts`'s. A pane with no folder listing behind it (search results,
 * the servers list) isn't comparable yet, and says so.
 */

import { getSelectionEntries } from '#lib/tauri-commands/index.js'
import { resolveCompareInputs, type CompareCandidate, type CompareRefusal } from '#lib/file-compare/compare-inputs.js'
import { openCompareWindow } from '#lib/file-compare/open-compare.js'
import { addToast } from '#lib/ui/toast/index.js'
import { nextStepToast, retireNextStepToast } from '#lib/ui/toast/next-step-toast.js'
import { tString } from '#lib/intl/messages.svelte.js'
import { getAppLogger } from '#lib/logging/logger.js'
import { readPressedRows, type PressedRows } from '../pane/listing/pressed-rows'
import type { FilePaneAPI } from '../pane/types'

const log = getAppLogger('fileExplorer')

export interface CompareByContentDeps {
  getPaneRef: (pane: 'left' | 'right') => FilePaneAPI | undefined
  getFocusedPane: () => 'left' | 'right'
  getShowHiddenFiles: () => boolean
}

const REFUSAL_TOASTS: Record<CompareRefusal | 'unsupportedPane' | 'couldNotRead', () => string> = {
  needsTwoFiles: () => tString('compare.entry.needsTwoFiles'),
  tooMany: () => tString('compare.entry.tooMany'),
  directory: () => tString('compare.entry.directory'),
  unsupportedPane: () => tString('compare.entry.unsupportedPane'),
  couldNotRead: () => tString('compare.entry.couldNotRead'),
}

const TOAST_ID = 'compare-by-content'

function refuse(reason: keyof typeof REFUSAL_TOASTS): void {
  addToast(REFUSAL_TOASTS[reason](), {
    level: 'info',
    ...(reason === 'couldNotRead' ? { id: TOAST_ID } : nextStepToast(TOAST_ID)),
  })
}

/** The cursor entry of a pane as a candidate, `null` when the pane has none to act on. */
async function cursorCandidate(pane: FilePaneAPI): Promise<CompareCandidate | null> {
  const entry = await pane.refreshCursorEntry()
  if (!entry) return null
  return { path: entry.path, name: entry.name, isDirectory: entry.isDirectory, volumeId: pane.getVolumeId() }
}

/**
 * The focused pane's selection as candidates: empty when nothing is selected, `null` when the
 * read refused (it already told the user why the rows weren't ready).
 */
async function selectedCandidates(pane: FilePaneAPI, includeHidden: boolean): Promise<CompareCandidate[] | null> {
  const volumeId = pane.getVolumeId()
  const read = ({ listingId, backendRows, expectedSequence }: PressedRows) =>
    getSelectionEntries(listingId, includeHidden, backendRows, expectedSequence)
  const pressed = await readPressedRows(pane, read, { cursorFallback: false })
  if (pressed.kind === 'refused') return null
  if (pressed.kind === 'none') return []
  return pressed.value.map((entry) => ({
    path: entry.path,
    name: entry.name,
    isDirectory: entry.isDirectory,
    volumeId,
  }))
}

export async function compareByContent(deps: CompareByContentDeps): Promise<void> {
  const focused = deps.getFocusedPane()
  const left = deps.getPaneRef('left')
  const right = deps.getPaneRef('right')
  const focusedPane = focused === 'left' ? left : right
  if (!left || !right || !focusedPane) return
  try {
    const focusedSelected = await selectedCandidates(focusedPane, deps.getShowHiddenFiles())
    if (focusedSelected === null) return
    // Two selected files are the pair outright, and more than two are refused; fewer read each pane's cursor.
    const needsCursors = focusedSelected.length < 2
    if (needsCursors && (left.getListingId() === '' || right.getListingId() === '')) {
      refuse('unsupportedPane')
      return
    }
    const [leftCursor, rightCursor] = needsCursors
      ? await Promise.all([cursorCandidate(left), cursorCandidate(right)])
      : [null, null]
    const inputs = resolveCompareInputs({ focusedSelected, leftCursor, rightCursor })
    if ('refuse' in inputs) {
      refuse(inputs.refuse)
      return
    }
    retireNextStepToast(TOAST_ID)
    await openCompareWindow(inputs.left, inputs.right)
  } catch (e) {
    log.warn("compare by content couldn't read the panes: {error}", { error: e })
    refuse('couldNotRead')
  }
}
