/**
 * Opens the tag editor (⌃T, or "Tags…" in the right-click menu) on the focused pane's
 * selection, else its cursor row, hung off the cursor row. Only where a tag can be stored
 * there (`rowCanHoldTags`: a volume with extended attributes, a real entry on it), the same
 * gate the menu's color circles pass; elsewhere it does nothing, as the greyed menu row says. A
 * search results pane stores nothing itself, so there the gate asks the drive the files are on.
 *
 * The popover reads what the paths carry itself (`get_tags_on_selection`); this reads the
 * press's paths once, which its apply writes to.
 */

import { getSelectionSnapshot } from '#lib/tauri-commands/index.js'
import { getAppLogger } from '#lib/logging/logger.js'
import { lastName, parentOrRoot } from '#lib/path/grammar.js'
import {
  getSnapshot,
  NO_LISTING,
  resolveSnapshotPaths,
  snapshotIdFromPanePath,
} from '#lib/search/snapshot-store.svelte.js'
import { readPressedRows } from '../pane/listing/pressed-rows'
import { rowCanHoldTags } from '../pane/volume/row-capabilities'
import type { createDialogState } from '../pane/dialogs/dialog-state.svelte'
import type { PaneAccess } from '../pane/pane-access'
import type { PendingPressKeys, WaitingPress } from '../pane/file-operations/pending-press-keys'

const log = getAppLogger('fileExplorer')

type DialogState = ReturnType<typeof createDialogState>

export async function openTagEditor(
  access: PaneAccess,
  dialogs: DialogState,
  pendingPressKeys: PendingPressKeys,
): Promise<void> {
  await pendingPressKeys.run({ byPerson: true }, (waiting) => showTagEditor(access, dialogs, waiting))
}

/** What the press acts on, and where those rows are. */
interface TaggableRows {
  listingId: string
  paths: string[]
  volumeId: string
  /** Where a rename's scopes start. */
  folderPath: string
}

/** Answers whether the editor opened. */
async function showTagEditor(access: PaneAccess, dialogs: DialogState, waiting: WaitingPress): Promise<boolean> {
  const side = access.getFocusedPane()
  const paneRef = access.getPaneRef(side)
  if (!paneRef) return false
  const snapshotId = snapshotIdFromPanePath(access.getPanePath(side))
  const rows =
    snapshotId === null
      ? await rowsOfListing(access, side, paneRef, waiting)
      : rowsOfSnapshot(snapshotId, paneRef.getSelectedIndices(), paneRef.getCursorIndex())
  if (rows === null || rows.paths.length === 0) return false
  const anchor = paneRef.getCursorRowElement()
  if (!anchor || !waiting.goOn()) return false
  dialogs.showTagEditor({
    ...rows,
    anchor,
    itemName: rows.paths.length === 1 ? lastName(rows.paths[0]) : null,
    sourcePaneSide: side,
  })
  return true
}

/** A search results pane's rows, on the one drive the search covered. A row that takes no tag is left out. */
function rowsOfSnapshot(snapshotId: string, selectedIndices: number[], cursorIndex: number): TaggableRows | null {
  const volumeId = getSnapshot(snapshotId)?.volumeId
  if (volumeId === undefined) return null
  const paths = resolveSnapshotPaths(snapshotId, selectedIndices, cursorIndex).filter((path) =>
    rowCanHoldTags(volumeId, path),
  )
  if (paths.length === 0) return null
  // Results come from anywhere, and a folder holding them all can be the whole disk, so a rename
  // starts at the first one's.
  return { listingId: NO_LISTING, paths, volumeId, folderPath: parentOrRoot(paths[0]) }
}

/** The rows pressed in a folder's pane, or `null` where no tag can be stored or the read was called off. */
async function rowsOfListing(
  access: PaneAccess,
  side: 'left' | 'right',
  paneRef: NonNullable<ReturnType<PaneAccess['getPaneRef']>>,
  waiting: WaitingPress,
): Promise<TaggableRows | null> {
  const listingId = paneRef.getListingId()
  const volumeId = access.getPaneVolumeId(side)
  const folderPath = access.getPanePath(side)
  if (!listingId || !rowCanHoldTags(volumeId, folderPath)) return null
  const includeHidden = access.getShowHiddenFiles()
  let pressed
  try {
    pressed = await readPressedRows(
      paneRef,
      async ({ backendRows, expectedSequence }) =>
        (await getSelectionSnapshot(listingId, includeHidden, backendRows, expectedSequence)).paths,
      { cursorFallback: true, isCalledOff: waiting.isCalledOff },
    )
  } catch (error) {
    log.warn('openTagEditor: reading the selection threw, bailing. error={error}', { error })
    return null
  }
  return pressed.kind === 'read' ? { listingId, paths: pressed.value, volumeId, folderPath } : null
}
