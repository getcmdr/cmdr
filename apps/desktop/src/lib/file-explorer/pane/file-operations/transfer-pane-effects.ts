/**
 * Everything a settled transfer does to the PANES, and the only module that can
 * do it.
 *
 * Every effect here reads birth context (which pane started the operation, in
 * which folder, of which type), so it exists once, bound to the birth slot. An
 * adopted view is built without it — that's what makes "an adopted view's
 * outcome handlers touch no pane" structural rather than a convention:
 * `adopted-operation.svelte.ts` has no reference to reach the pane work with.
 * `DETAILS.md` § "Birth context".
 */

import { refreshListing } from '#lib/tauri-commands/index.js'
import type { TransferOperationType } from '../../types'
import type { FilePaneAPI } from '../types'
import type { TransferProgressPropsData } from '../dialogs/dialog-props'

/** The pane handles the effects run against. A subset of `DialogStateDeps`. */
export interface TransferPaneEffectsDeps {
  getLeftPaneRef: () => FilePaneAPI | undefined
  getRightPaneRef: () => FilePaneAPI | undefined
}

/** Tops a pane's listing up from the backend so file diffs are emitted promptly. */
function refreshPaneListing(paneRef: FilePaneAPI | undefined): void {
  const listingId = paneRef?.getListingId()
  // Unforced: a top-up after a transfer. A watcher-backed volume has already
  // patched the cache per file, and re-reading an MTP folder here costs ~17 s.
  if (listingId) void refreshListing(listingId, false)
}

/**
 * Builds the pane effects for one dialog state. `getBirthProps` reads the live
 * birth slot, so the effects always act on the operation currently in flight
 * and are inert (no pane touched) once it is settled and the slot is empty.
 */
export function createTransferPaneEffects(
  deps: TransferPaneEffectsDeps,
  getBirthProps: () => TransferProgressPropsData | null,
) {
  function getSourcePaneRef(): FilePaneAPI | undefined {
    return getBirthProps()?.sourcePaneSide === 'left' ? deps.getLeftPaneRef() : deps.getRightPaneRef()
  }

  /**
   * Whether the birth context still describes the source pane.
   *
   * The axis for a view's pane work is FRESH versus STALE context, not "did this
   * view start the operation": a pane that navigated away mid-transfer holds a
   * selection the user made somewhere else, and the archive-password re-dispatch
   * re-snapshots against wherever the pane is now. Refreshing a listing is
   * harmless either way, but changing a selection is not, so the selection work
   * asks this first.
   *
   * Comparing the pane's current folder to the one the operation was born in is
   * the honest cheap test. No pane at all means nothing to speak for.
   */
  function sourcePaneStillShowsBirthFolder(): boolean {
    const props = getBirthProps()
    const paneRef = getSourcePaneRef()
    if (!props || !paneRef) return false
    return paneRef.getCurrentPath() === props.sourceFolderPath
  }

  /** A copy's or move's half of `refreshPanesAfterTransfer`: the destination, plus the source when it changed. */
  function refreshCopyOrMovePanes(props: TransferProgressPropsData | null, sourceUnchanged: boolean): void {
    const destPaneRef = props?.direction === 'right' ? deps.getRightPaneRef() : deps.getLeftPaneRef()
    const sourcePaneRef = props?.direction === 'right' ? deps.getLeftPaneRef() : deps.getRightPaneRef()

    // Force backend to re-read directories and emit diffs. The file watcher may
    // not have fired yet (common for instant renames on Linux), leaving stale cache.
    refreshPaneListing(destPaneRef)
    // A same-folder copy changes the source listing too; its rename follow-up
    // must not depend on a watcher that may still be arming after navigation.
    const opType = props?.operationType
    const copiedIntoSource = opType === 'copy' && sourcePaneRef?.getCurrentPath() === props?.destinationPath
    if ((opType === 'move' && !sourceUnchanged) || copiedIntoSource) {
      refreshPaneListing(sourcePaneRef)
    }
  }

  return {
    /** Takes the source pane's selection snapshot for the operation about to run. */
    snapshotSourcePaneSelection(): void {
      void getSourcePaneRef()?.snapshotSelectionForOperation()
    },

    /** Drops the source pane's operation snapshot and its selection, the tail every
     *  settled transfer runs. Skipped for a pane that has navigated since the
     *  operation was born: the selection there is one the user made somewhere
     *  else, and this operation has no business clearing it. The same goes for a
     *  selection a tool made here since, and for one made after the pane left the
     *  folder and came back. */
    clearSourcePaneAfterTransfer(): void {
      if (!sourcePaneStillShowsBirthFolder()) return
      // Not this operation's any more. A tool's next call acts on what the tool selected here.
      if (getSourcePaneRef()?.clearOperationSnapshot() === 'released') return
      getSourcePaneRef()?.clearSelection()
    },

    /** Lets go of the source pane's selection and leaves it as it is: the operation was refused with everything
     *  still there, so the person can take the refused items out of it and go on. */
    leaveSourcePaneSelection(): void {
      if (sourcePaneStillShowsBirthFolder()) getSourcePaneRef()?.clearOperationSnapshot()
    },

    /** Drops the selection a background start was pressed on. It never held it (the
     *  dialog that would have is skipped), so there's no hold to ask: ❌ not
     *  `clearSourcePaneAfterTransfer`, which reads "no hold" as "leave it alone". */
    dropSelectionAtBackgroundStart(): void {
      if (!sourcePaneStillShowsBirthFolder()) return
      getSourcePaneRef()?.clearOperationSnapshot()
      getSourcePaneRef()?.clearSelection()
    },

    /** Adjusts source pane selection after a cancelled operation based on the snapshot state. */
    adjustSelectionAfterCancel(op: TransferOperationType): void {
      // Same rule as `clearSourcePaneAfterTransfer`: a pane showing a different
      // folder has a selection that isn't this operation's to restore or clear.
      if (!sourcePaneStillShowsBirthFolder()) return
      const prevSnapshot = getSourcePaneRef()?.clearOperationSnapshot()
      if (prevSnapshot === 'released') return
      if (prevSnapshot === 'all' && op !== 'copy' && op !== 'compress' && op !== 'attributes') {
        // Re-select all survivors (move/delete/trash changed the source listing;
        // copy, compress, and Change attributes leave its rows intact, so indices still hold)
        void getSourcePaneRef()?.selectAll()
      } else if (prevSnapshot == null) {
        // The names were never read, so there's nothing to restore: clear.
        getSourcePaneRef()?.clearSelection()
      }
      // For 'all' + copy: source listing unchanged, existing indices still valid
      // For array snapshot: selection already reflects survivors from diff-driven adjustment
    },

    /**
     * Refreshes panes after a transfer settles. For move/delete/trash, refresh both panes.
     *
     * `sourceUnchanged`: the operation took nothing out of its source (a cancel
     * that processed no file), so the source folder, and for a delete or trash
     * every pane, has nothing to re-read. Skipped, because a local re-read is a
     * full listing: 6 s for a 200,000-file folder after a cancelled move that
     * moved nothing (#1978). The watcher stays the authority for anything the op
     * did touch. A move or copy still tops up its DESTINATION, where a cancelled
     * copy may have made a folder before its first file.
     */
    refreshPanesAfterTransfer({ sourceUnchanged = false }: { sourceUnchanged?: boolean } = {}): void {
      const props = getBirthProps()
      const opType = props?.operationType

      // Change attributes changes items in place: the engine's `notify_mutation` already patched
      // every listing showing them, it takes no space, and it has no destination to top up.
      if (opType === 'attributes') return

      if (opType === 'delete' || opType === 'trash') {
        // Delete/trash: refresh both panes (both might show the affected directory),
        // unless it removed nothing.
        if (!sourceUnchanged) {
          refreshPaneListing(deps.getLeftPaneRef())
          refreshPaneListing(deps.getRightPaneRef())
        }
      } else {
        refreshCopyOrMovePanes(props, sourceUnchanged)
      }

      // Refresh disk space on both panes (both might be on the same volume)
      void deps.getLeftPaneRef()?.refreshVolumeSpace()
      void deps.getRightPaneRef()?.refreshVolumeSpace()
    },
  }
}
