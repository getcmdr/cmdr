import { getSnapshot, resolveSnapshotEntries, snapshotIdFromPanePath } from '#lib/search/snapshot-store.svelte.js'
import {
  type TransferContext,
  type TransferDialogPropsDraft,
  buildTransferPropsFromSelection,
  buildTransferPropsFromCursor,
  buildTransferPropsFromSnapshot,
} from './transfer-operations'
import { capabilitiesForPane } from '../volume/volume-capabilities'
import { announceRowsStillSettling, refuseOpening, retireRowsRefusal } from './operation-start-gate'
import { passesHomeFolderGuard } from '../navigate/home-folder-guard'
import { ROW_SETTLE_BUDGET_MS } from '../listing/pressed-rows'
import { toBackendSelectionOrCursor } from '#lib/file-operations/transfer/transfer-dialog-utils.js'
import { addToast } from '#lib/ui/toast/index.js'
import { tString } from '#lib/intl/messages.svelte.js'
import type { DialogOperation } from '#lib/file-operations/write-operation-types.js'
import type { DuplicateFollowUp } from './duplicate-rename'
import type { FilePaneAPI, OpenTransferDialogArgs } from '../types'
import type { createDialogState } from '../dialogs/dialog-state.svelte'
import type { PaneAccess } from '../pane-access'
import { queuedForTransfer, type WaitingPress } from './pending-press-keys'

type DialogState = ReturnType<typeof createDialogState>

/**
 * The last step of every transfer entry from the keyboard, the menu, and MCP: read what the
 * source pane offers (its selection, else the cursor row; a search-results snapshot, else a
 * backend listing) and open the transfer dialog on it. The guards before it (the start gate,
 * the destination guard) live in `file-operation-commands.ts`.
 */
export function createTransferDialogOpener(
  access: PaneAccess,
  dialogs: Pick<DialogState, 'showTransfer' | 'showHomeFolderRefusal'>,
) {
  /** Builds a TransferContext from pane state. */
  function buildTransferContext(pane: 'left' | 'right', mcpRequestId?: string): TransferContext {
    const other = access.otherPane(pane)
    return {
      mcpRequestId,
      showHiddenFiles: access.getShowHiddenFiles(),
      sourcePath: access.getPanePath(pane),
      destPath: access.getPanePath(other),
      sourceVolumeId: access.getPaneVolumeId(pane),
      destVolumeId: access.getPaneVolumeId(other),
    }
  }

  /**
   * Builds transfer dialog props for a search-results source pane.
   * The snapshot view has no backend listing, so the listing-id-driven
   * builders don't apply; we read the snapshot directly and feed
   * absolute paths into `buildTransferPropsFromSnapshot`. Returns `null`
   * when there's no snapshot or nothing under the cursor / selection —
   * `resolveSnapshotEntries` answers both with an empty list.
   *
   * `canBeSource: true` per the `search-results` capability row: source-side
   * operations always run against the real underlying files. The volume they run
   * against is the one the search covered, which the snapshot carries
   * (`SearchSnapshot.volumeId`), so a phone unplugged under the pane still names
   * the phone rather than falling back to the boot drive. After a move completes,
   * `dialog-state::handleTransferComplete` already purges moved paths from every
   * snapshot via `removeEntryFromAllSnapshots`.
   */
  function buildSnapshotTransferProps(
    operationType: DialogOperation,
    sourcePaneRef: FilePaneAPI | undefined,
    pane: 'left' | 'right',
  ) {
    const snapshotId = snapshotIdFromPanePath(sourcePaneRef?.getCurrentPath() ?? '')
    if (snapshotId === null) return null

    const selectedIndices = sourcePaneRef?.getSelectedIndices() ?? []
    const cursorIndex = sourcePaneRef?.getCursorIndex() ?? 0
    const entries = resolveSnapshotEntries(snapshotId, selectedIndices, cursorIndex)
    if (entries.length === 0) return null
    const snapshot = getSnapshot(snapshotId)
    if (!snapshot) return null

    const sourcePaths = entries.map((entry) => entry.path)
    const isDirectoryFlags = entries.map((entry) => entry.isDirectory)

    const other = access.otherPane(pane)
    return buildTransferPropsFromSnapshot(
      operationType,
      sourcePaths,
      isDirectoryFlags,
      pane === 'left',
      access.getPanePath(other),
      access.getPaneVolumeId(other),
      snapshot.volumeId,
    )
  }

  function transferSourceIsCurrent(source: {
    ref: FilePaneAPI
    pane: 'left' | 'right'
    listingId: string
    generation: number
  }): boolean {
    return (
      access.getPaneRef(source.pane) === source.ref &&
      source.ref.getListingId() === source.listingId &&
      source.ref.getViewGeneration() === source.generation
    )
  }

  /** Extract with nothing it can take: says so in place of a dialog that would have nothing to offer. */
  function refuseNoArchive(mcpRequestId: string | undefined): false {
    const message = tString('fileOperations.extract.noArchiveToast')
    refuseOpening(mcpRequestId, { kind: 'source', message }, () => {
      addToast(message, { level: 'info' })
    })
    return false
  }

  /** Stamps who asked, and how, onto the dialog props, whichever source built them, and
   *  opens the dialog. A MOVE of the person's own home folder (or a folder holding it) is
   *  asked about first and refused in its place, so its confirm UI never shows
   *  (`home-folder-guard.ts`). Answers whether the dialog opened. */
  async function showWithTrigger(
    props: TransferDialogPropsDraft,
    trigger: OpenTransferDialogArgs,
    waiting: WaitingPress,
  ): Promise<boolean> {
    if (props.operationType === 'extract' && !props.extractable) return refuseNoArchive(trigger.mcpRequestId)
    if (props.operationType === 'move') {
      const request = {
        sources: props.sourcePaths,
        volumeId: props.sourceVolumeId,
        action: 'move' as const,
        mcpRequestId: trigger.mcpRequestId,
        // Both builders this opener uses count kinds from the rows, so the count is exact.
        holdsFolders: props.folderCount > 0,
      }
      if (!(await passesHomeFolderGuard(dialogs, request))) return false
    }
    // F5/F6 is a person at the keyboard directing this transfer, so a single-item
    // duplicate ends in the rename editor. ❗ Anyone else's takes the same route every
    // other trigger does: an agent's copy has no business pulling focus into a text
    // field in front of whoever is watching, where the next keystroke edits a name.
    const duplicateFollowUp: DuplicateFollowUp = trigger.initiator === 'user' ? 'openRenameEditor' : 'nothing'
    // Asked only now, past the home-folder guard: a key held for a dialog must never answer that
    // guard's alert instead. ❌ Not in the dialog: with confirmations skipped there's none.
    const held = waiting.goOn()
    if (!held) return false
    dialogs.showTransfer({
      ...props,
      presetOnConflict: trigger.onConflict,
      initiator: trigger.initiator,
      guard: trigger.guard,
      duplicateFollowUp,
      ...queuedForTransfer(held),
    })
    return true
  }

  /**
   * Waits, when the press was on a selection, for the source rows to settle. Answers `false`
   * after telling the user why nothing starts: the budget ran out, the selection vanished, or
   * the pane moved to another listing. A press on a selection never quietly turns into a press
   * on the cursor row, and never carries over to a different listing: both would act on items
   * the user didn't pick.
   */
  async function rowsSettled(
    ref: FilePaneAPI,
    press: {
      onSelection: boolean
      listingId: string
      deadline: number
      mcpRequestId?: string
      isCalledOff: () => boolean
    },
  ): Promise<boolean> {
    const hasSelection = ref.getSelectedIndices().length > 0
    const stillTheSamePress = press.onSelection === hasSelection && ref.getListingId() === press.listingId
    const settled =
      stillTheSamePress &&
      (!hasSelection || ref.isRowStateReady() || (await ref.whenRowStateReady(press.deadline - Date.now())))
    if (settled) retireRowsRefusal()
    else if (!press.isCalledOff()) announceRowsStillSettling(press.mcpRequestId, ref.getRowState().unsettledBy())
    return settled
  }

  /** Builds the dialog props from the pane's backend listing: the selection, else the cursor row. */
  async function buildListingProps(
    operationType: DialogOperation,
    ref: FilePaneAPI,
    pane: 'left' | 'right',
    press: { onSelection: boolean; deadline: number; mcpRequestId?: string; isCalledOff: () => boolean },
  ) {
    const listingId = ref.getListingId()
    if (!listingId) return null
    const context = {
      ...buildTransferContext(pane, press.mcpRequestId),
      deadline: press.deadline,
      isCalledOff: press.isCalledOff,
    }
    const isLeft = pane === 'left'
    const generation = ref.getViewGeneration()
    // A quick filter's rows are only some of the folder's, however many of them are selected.
    const isWholeFolder = press.onSelection && ref.isAllSelected() && !ref.isQuickFilterActive()
    // As pressed, ❌ not as the pane stands now: a selection cleared while the rows settled would
    // otherwise turn into the cursor row.
    const props = press.onSelection
      ? await buildTransferPropsFromSelection(operationType, ref, isLeft, context)
      : await buildTransferPropsFromCursor(operationType, ref, isLeft, context)
    return props ? { props: { ...props, ...(isWholeFolder ? { isWholeFolder } : {}) }, listingId, generation } : null
  }

  /**
   * Selected row numbers only mean something against settled rows, and the rows can move under the
   * build (a listing reload, a resort, a watcher diff). Either way the press used to vanish: F5 did
   * nothing. So wait for the rows (`whenRowStateReady` is event-driven) and rebuild if they moved
   * meanwhile, within one budget. Past it, the user hears why nothing started, never silence.
   */
  async function openOnceRowsSettle(
    operationType: DialogOperation,
    ref: FilePaneAPI,
    pane: 'left' | 'right',
    trigger: OpenTransferDialogArgs,
    waiting: WaitingPress,
  ): Promise<boolean> {
    const { mcpRequestId } = trigger
    const press = {
      onSelection: ref.getSelectedIndices().length > 0,
      listingId: ref.getListingId(),
      deadline: Date.now() + ROW_SETTLE_BUDGET_MS,
      mcpRequestId,
      isCalledOff: waiting.isCalledOff,
    }
    for (;;) {
      if (!(await rowsSettled(ref, press))) return false
      const built = await buildListingProps(operationType, ref, pane, press)
      if (!built) return false
      const { props, listingId, generation } = built
      if (transferSourceIsCurrent({ ref, pane, listingId, generation })) {
        return showWithTrigger(props, trigger, waiting)
      }
      // The pane itself was swapped out (a tab switch), so the press belonged to rows that
      // are gone: dropping it is right. Otherwise the same rows moved; build again.
      if (access.getPaneRef(pane) !== ref) return false
      if (Date.now() >= press.deadline) {
        if (!press.isCalledOff()) announceRowsStillSettling(mcpRequestId)
        return false
      }
    }
  }

  /**
   * Opens the unified transfer dialog for all volume types (local, MTP, search-results, etc.).
   * Answers whether it did: a `false` may already have told the user, and any MCP caller, why.
   */
  async function openUnifiedTransferDialog(
    operationType: DialogOperation,
    sourcePaneRef: FilePaneAPI | undefined,
    pane: 'left' | 'right',
    trigger: OpenTransferDialogArgs,
    /** The person's wait, which holds what they press meanwhile (`pending-press-keys.ts`). */
    waiting: WaitingPress,
  ): Promise<boolean> {
    const { mcpRequestId } = trigger

    // ❌ A tool never takes the cursor row (#2369): it checked the selection before it asked, and a
    // click can have cleared it since. The round trip answers that nothing opened.
    if (mcpRequestId !== undefined && !sourcePaneRef?.getSelectedIndices().length) return false

    // Snapshot source pane: no backend listing exists, so the listing-id-driven
    // builders don't apply — build from the snapshot's selected (or cursor)
    // entries. Routed off the kind's `hasBackendListing` capability, not a
    // `volumeId === 'search-results'` string compare. Among kinds that reach
    // this transfer opener, search-results is the only `!hasBackendListing` one
    // (a network pane can't be a transfer source — `canBeSource: false`).
    if (!capabilitiesForPane(access.getPaneVolumeId(pane), access.getPanePath(pane)).hasBackendListing) {
      const snapshotProps = buildSnapshotTransferProps(operationType, sourcePaneRef, pane)
      if (!snapshotProps) return operationType === 'extract' && refuseNoArchive(mcpRequestId)
      return showWithTrigger(snapshotProps, trigger, waiting)
    }
    if (!sourcePaneRef) return false
    // On the `..` row with nothing selected, F5 has nothing to say either; Extract names what it's missing.
    const pressedRows = toBackendSelectionOrCursor(
      sourcePaneRef.getSelectedIndices(),
      sourcePaneRef.getCursorIndex(),
      sourcePaneRef.hasParentEntry(),
    )
    if (operationType === 'extract' && pressedRows.length === 0) return refuseNoArchive(mcpRequestId)

    return openOnceRowsSettle(operationType, sourcePaneRef, pane, trigger, waiting)
  }

  return { openUnifiedTransferDialog }
}
