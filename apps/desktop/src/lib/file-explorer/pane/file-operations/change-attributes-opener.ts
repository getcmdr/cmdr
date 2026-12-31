/**
 * Opens the Change attributes dialog over a pane's selection (the focused pane's unless the
 * press names one), else its cursor row; or the cursor row alone for a press about one item
 * (`cursorPath`, the "Tell me about this" card's Permissions line), and only while it's that item. The dialog reads what it shows itself
 * (`overviewReadForPress`, Rust's aggregate); this reads the same press's paths once, which the
 * confirm starts the operation on. A folder where nothing can change still opens it: the dialog
 * says why (its read's reason). Only the search-results snapshot, which has no listing to read,
 * says so in an alert instead, or, to the `initiate_change_attributes` tool, in its refusal.
 */

import { getDeleteSelection } from '#lib/tauri-commands/index.js'
import { tString } from '#lib/intl/messages.svelte.js'
import { getAppLogger } from '#lib/logging/logger.js'
import { overviewReadForPress } from '#lib/file-operations/attributes/overview-read.js'
import { capabilitiesForPane } from '../volume/volume-capabilities'
import { answeringDialogOpen, operationStartIsBlocked, refuseOpening } from './operation-start-gate'
import { readCursorRow, readPressedRows, type PressedRows } from '../listing/pressed-rows'
import type { createDialogState } from '../dialogs/dialog-state.svelte'
import type { PaneAccess } from '../pane-access'
import { isPersonAtKeyboard, type PendingPressKeys, type WaitingPress } from './pending-press-keys'
import type { OpenChangeAttributesDialogArgs } from '../types'

const log = getAppLogger('fileExplorer')

type DialogState = ReturnType<typeof createDialogState>

export async function openChangeAttributesDialog(
  access: PaneAccess,
  dialogs: DialogState,
  pendingPressKeys: PendingPressKeys,
  args: OpenChangeAttributesDialogArgs,
): Promise<void> {
  await answeringDialogOpen(args.mcpRequestId, () =>
    pendingPressKeys.run({ byPerson: isPersonAtKeyboard(args) }, (waiting) =>
      showChangeAttributesDialog(access, dialogs, args, waiting),
    ),
  )
}

/** Whether a press about one item (`cursorPath`) still found that item, and it alone. */
function isStillAbout(cursorPath: string | undefined, paths: string[]): boolean {
  return cursorPath === undefined || (paths.length === 1 && paths[0] === cursorPath)
}

async function showChangeAttributesDialog(
  access: PaneAccess,
  dialogs: DialogState,
  { pane, prefill, mcpRequestId, initiator, guard, cursorPath }: OpenChangeAttributesDialogArgs,
  waiting: WaitingPress,
): Promise<boolean> {
  if (operationStartIsBlocked(mcpRequestId)) return false
  const sourcePane = pane ?? access.getFocusedPane()
  const sourcePaneRef = access.getPaneRef(sourcePane)
  const sourceVolumeId = access.getPaneVolumeId(sourcePane)
  const sourceFolderPath = access.getPanePath(sourcePane)
  if (!capabilitiesForPane(sourceVolumeId, sourceFolderPath).hasBackendListing) {
    const message = tString('fileOperations.attributes.unavailable.notSupportedHere')
    refuseOpening(mcpRequestId, { kind: 'source', message }, () => {
      dialogs.showAlert(tString('fileOperations.attributes.title'), message)
    })
    return false
  }
  const listingId = sourcePaneRef?.getListingId()
  if (!sourcePaneRef || !listingId) return false
  const includeHidden = access.getShowHiddenFiles()
  const { isCalledOff } = waiting
  let pressed
  try {
    // Paths and counts only: no entry is shown here, so no preview is read.
    const read = async (rows: PressedRows) => ({
      rows,
      ...(await getDeleteSelection(listingId, includeHidden, rows.backendRows, rows.expectedSequence, 0)),
    })
    pressed =
      cursorPath === undefined
        ? await readPressedRows(sourcePaneRef, read, {
            // ❌ Never for a tool (#2369): the selection it checked can be gone by now.
            cursorFallback: mcpRequestId === undefined,
            mcpRequestId,
            isCalledOff,
          })
        : await readCursorRow(sourcePaneRef, read, { mcpRequestId, isCalledOff })
  } catch (error) {
    log.warn('openChangeAttributesDialog: reading the selection threw, bailing. error={error}', { error })
    return false
  }
  if (pressed.kind !== 'read' || pressed.value.paths.length === 0) return false
  const { rows, paths, fileCount, folderCount } = pressed.value
  if (!isStillAbout(cursorPath, paths)) {
    // The row under the cursor isn't the item the press was about any more (a watcher moved it).
    log.warn('openChangeAttributesDialog: the cursor row is no longer the item the press named, bailing')
    return false
  }
  if (!waiting.goOn()) return false
  dialogs.showChangeAttributes({
    sourcePaneSide: sourcePane,
    read: overviewReadForPress(sourcePaneRef, sourceVolumeId, includeHidden, {
      rows,
      onSelection: pressed.onSelection,
      paths,
    }),
    sourcePaths: paths,
    sourceFolderPath,
    sourceVolumeId,
    fileCount,
    folderCount,
    initiator,
    guard,
    prefill,
  })
  return true
}
