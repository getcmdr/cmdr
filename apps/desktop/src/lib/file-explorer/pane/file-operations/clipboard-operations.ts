import {
  getSelectionSnapshot,
  copyPathsToClipboard,
  cutPathsToClipboard,
  copyRemotePathsToClipboard,
  cutRemotePathsToClipboard,
  readClipboardFiles,
  resolvePathVolume,
  storedSpellings,
  asClipboardFilesError,
} from '#lib/tauri-commands/index.js'
import { basenameInVolume } from '#lib/path/grammar.js'
import { addToast, addToastForPane } from '#lib/ui/toast/index.js'
import { nextStepToast, retireNextStepToast } from '#lib/ui/toast/next-step-toast.js'
import { getSnapshot, resolveSnapshotPaths, snapshotIdFromPanePath } from '#lib/search/snapshot-store.svelte.js'
import { getAppLogger } from '#lib/logging/logger.js'
import { getMtpDisplayPath } from '#lib/mtp/mtp-path-utils.js'
import { formatNumber } from '#lib/file-explorer/selection/selection-info-utils.js'
import { deviceVolumeLabel } from '#lib/adb/adb-volume-label.js'
import { formatUnitList } from '#lib/intl/list-format.js'
import { tString } from '#lib/intl/messages.svelte.js'
import { shortcutAsText } from '#lib/shortcuts/reactive-shortcuts.svelte.js'
import type { ClipboardReadResult, MoveDoubt } from '#lib/tauri-commands/index.js'
import type { TransferOperationType } from '../../types'
import { buildTransferPropsFromDroppedPaths, getCommonParentPath } from './transfer-operations'
import { checkTransferDestinationGuard, checkTransferSourceGuard, sourceVolumeIdOrToast } from './transfer-entry'
import { operationStartIsBlocked } from './operation-start-gate'
import { readPressedRows } from '../listing/pressed-rows'
import { breadcrumbDisplayPath } from '../chrome/breadcrumb-bar'
import { capabilitiesFor, capabilitiesForPane } from '../volume/volume-capabilities'
import { rowIsOnPhoneOrServer } from '../volume/row-capabilities'
import { pasteClipboardContentAsFile } from './paste-clipboard-as-file'
import { passesHomeFolderGuard } from '../navigate/home-folder-guard'
import type { createDialogState } from '../dialogs/dialog-state.svelte'
import type { PaneAccess } from '../pane-access'
import type { PendingPressKeys, WaitingPress } from './pending-press-keys'

const log = getAppLogger('fileExplorer')

type DialogState = ReturnType<typeof createDialogState>

/** The pane a paste was pressed in, as it stood then. */
interface PasteDestination {
  pane: 'left' | 'right'
  path: string
  volumeId: string
}

/**
 * The key that runs a transfer command right now, formatted for display, for a
 * toast to name, or `undefined` once no key runs it.
 *
 * ❗ Read live, ❌ never a literal "F5", and ❌ never a fall back to the default: both
 * are rebindable in Settings > Shortcuts, and a default the user removed runs
 * nothing, so each toast has a sibling that names the command instead. Snapshot
 * semantics are right here: a toast is a moment's text, not a live-updating surface.
 */
function transferShortcut(commandId: 'file.copy' | 'file.move'): string | undefined {
  return shortcutAsText(commandId, 'toast')
}

/**
 * The "no files on the clipboard" toast, naming the key that copies files (`edit.copy`) while
 * one runs it, and saying the same without a key once the user has removed it.
 */
export function noFilesOnClipboardMessage(): string {
  const copyKey = shortcutAsText('edit.copy', 'toast')
  return copyKey === undefined
    ? tString('fileExplorer.clipboard.noFiles')
    : tString('fileExplorer.clipboard.noFilesWithKey', { combo: copyKey })
}

/**
 * The toast for a clipboard refusal a person can act on, or `null` for one only the log needs
 * (nothing to copy, which the gates above already explain; an OS without a file clipboard; an
 * OS failure).
 */
function clipboardFilesRefusalMessage(error: unknown): string | null {
  const refusal = asClipboardFilesError(error)
  if (refusal?.type === 'noPlainPath') {
    const name = basenameInVolume(refusal.path) ?? refusal.path
    return tString('fileExplorer.clipboard.noPlainPath', { name })
  }
  if (refusal?.type === 'unreadablePath') {
    return tString('fileExplorer.clipboard.unreadablePath', { path: refusal.path })
  }
  if (refusal?.type === 'sourceNotConnected') {
    return refusal.name === null
      ? tString('fileExplorer.clipboard.sourceNotFound')
      : tString('fileExplorer.clipboard.sourceNotConnected', { name: refusal.name })
  }
  if (refusal?.type === 'unreadableEntry') return tString('fileExplorer.clipboard.unreadableEntry')
  if (refusal?.type === 'tooMany') return tString('fileExplorer.clipboard.tooMany')
  if (refusal?.type === 'busy') return tString('fileExplorer.clipboard.busy')
  return null
}

/** What a copy or cut said last: the next one replaces it, so a copy that works answers a refusal. */
const COPY_TOAST_ID = 'clipboard-copy'
const PASTE_TOAST_ID = 'clipboard-paste-refused'

/**
 * Tells the person about a clipboard refusal they can act on, and logs every one: a refusal the
 * toast explains is an expected state (a warning), anything else an error.
 */
function reportClipboardFailure(what: string, error: unknown): void {
  const message = clipboardFilesRefusalMessage(error)
  if (message !== null) {
    // A busy clipboard asks for another go; the others for a rename first.
    const busy = asClipboardFilesError(error)?.type === 'busy'
    addToast(message, { level: 'warn', ...(busy ? { id: COPY_TOAST_ID } : nextStepToast(COPY_TOAST_ID)) })
    log.warn('{what} refused: {error}', { what, error })
    return
  }
  log.error('{what} failed: {error}', { what, error })
}

/**
 * True when this paste has nothing to do: a MOVE whose sources already sit
 * directly in the destination.
 *
 * A copy there is a different thing entirely (it duplicates each item under a
 * free ` (N)` name), so only a move can answer yes. A PARTIAL set still
 * dispatches: the backend leaves the ones already there alone and moves the
 * rest.
 *
 * Lexical, and deliberately so: the frontend holds paths and nothing else, and
 * the backend answers identity properly (`dev+ino` locally, a folded path on a
 * volume) for everything this misses. Missing a case costs a transfer that
 * moves nothing; the backend then does nothing, which is the same outcome one
 * step later.
 */
function pasteWouldMoveNothing(
  operationType: TransferOperationType,
  sourceVolumeId: string,
  sourcePaths: string[],
  dest: PasteDestination,
): boolean {
  if (operationType !== 'move') return false
  // A phone's folder has two spellings, `mtp://…/65537/Documents` and `/Documents`. ❗ Only on one
  // volume: this computer can have a `/Documents` too.
  const spelled = (path: string) => (sourceVolumeId === dest.volumeId ? getMtpDisplayPath(path) : path)
  const normDest = spelled(dest.path).replace(/\/+$/, '')
  return sourcePaths.every((path) => {
    const normSource = spelled(path).replace(/\/+$/, '')
    return normSource.substring(0, normSource.lastIndexOf('/')) === normDest
  })
}

/**
 * Resolves the file/folder split from `readClipboardFiles`'s per-path kind
 * flags. Returns the per-type counts only when the flags are present, length-
 * aligned with the paths, and every entry is known (no `null`). Otherwise
 * returns `null`, which the caller threads as omitted counts so the completion
 * toast falls back to the flattened file-count wording. All-or-nothing on
 * purpose: a partial split would misreport.
 */
export function splitClipboardKinds(
  isDirectory: (boolean | null)[] | undefined,
  pathCount: number,
): { fileCount: number; folderCount: number } | null {
  if (isDirectory === undefined || isDirectory.length !== pathCount) return null
  if (isDirectory.some((flag) => flag === null)) return null

  let fileCount = 0
  let folderCount = 0
  for (const isDir of isDirectory) {
    if (isDir) folderCount += 1
    else fileCount += 1
  }
  return { fileCount, folderCount }
}

/**
 * System-clipboard copy / cut / paste for the focused pane. Lifted out of
 * `DualPaneExplorer` so the server-and-phone, snapshot-pane, and cut-vs-copy
 * branches are headless-testable. Reads pane state through `PaneAccess`; opens the paste
 * transfer through the explorer's dialog state.
 */
export function createClipboardOperations(
  access: PaneAccess,
  dialogs: DialogState,
  /** Shared with the file commands: a paste waits on the clipboard, and holds what's pressed meanwhile. */
  pendingPressKeys: PendingPressKeys,
) {
  /** Whether the last thing a copy or cut said is "ready to move, paste to complete". */
  let saidReadyToMove = false

  /** A paste started, so nothing is left for that message to ask. */
  function retireReadyToMove(): void {
    if (saidReadyToMove) retireNextStepToast(COPY_TOAST_ID)
    saidReadyToMove = false
  }

  /** Gathers pane state needed for clipboard copy/cut. Returns null if unavailable. */
  function getClipboardPaneState() {
    const sourcePaneRef = access.getPaneRef(access.getFocusedPane())
    const listingId = sourcePaneRef?.getListingId()
    if (!sourcePaneRef || !listingId) return null

    const volumeId = access.getPaneVolumeId(access.getFocusedPane())
    const path = access.getPanePath(access.getFocusedPane())

    return { paneRef: sourcePaneRef, listingId, volumeId, path }
  }

  /**
   * The one source guard (`transfer-entry.ts::checkTransferSourceGuard`): a pane that
   * can't be a source (a server's share list) puts nothing on the clipboard, and says why.
   */
  function refusedAsSource(state: { volumeId: string; path: string }): boolean {
    const source = checkTransferSourceGuard(state.volumeId, state.path)
    if (source.ok) return false
    addToast(source.alert.message, { level: 'info', id: COPY_TOAST_ID })
    return true
  }

  /**
   * The paths a copy or cut puts on the clipboard: the selection, else the cursor
   * row, read only while the rows are the ones the pane applied. A watcher insert
   * above them renumbers the rows, and the old numbers would put the neighbor on
   * the clipboard (and move it on the next paste, for a cut). `readPressedRows`
   * waits out a busy folder. `null` means nothing goes on the clipboard,
   * announced when the rows never settled.
   */
  async function readClipboardSourcePaths(state: NonNullable<ReturnType<typeof getClipboardPaneState>>) {
    const pressed = await readPressedRows(
      state.paneRef,
      async ({ backendRows, expectedSequence }) =>
        (await getSelectionSnapshot(state.listingId, access.getShowHiddenFiles(), backendRows, expectedSequence)).paths,
      { cursorFallback: true },
    )
    return pressed.kind === 'read' && pressed.value.length > 0 ? pressed.value : null
  }

  /**
   * The copy-out hint for a ROUTED pane (kind-from-path), or `null` when the pane
   * isn't one. The system clipboard can't carry a routed path — an archive-inner
   * entry, a virtual `.git` snapshot entry, and a file in a restic backup are none
   * of them OS-resolvable files — so ⌘C/⌘X are refused and the user is pointed at the copy (and
   * move) keys, with a hint per kind.
   * A backup can't be moved out of, so its hint names copy only; a copy key the user removed
   * drops the hint to the command names, since naming move alone would hide the safe road.
   */
  function routedCopyOutHint(volumeId: string, path: string): string | null {
    const kind = capabilitiesForPane(volumeId, path).kind
    const copyKey = transferShortcut('file.copy')
    const moveKey = transferShortcut('file.move')
    if (kind === 'restic') {
      return copyKey === undefined
        ? tString('fileExplorer.restic.copyOutWithoutKey')
        : tString('fileExplorer.restic.copyOutWithKey', { copyKey })
    }
    if (kind === 'archive') {
      if (copyKey === undefined) return tString('fileExplorer.archive.copyOutWithoutKey')
      if (moveKey === undefined) return tString('fileExplorer.archive.copyOutWithCopyKey', { copyKey })
      return tString('fileExplorer.archive.copyOutWithKeys', { copyKey, moveKey })
    }
    if (kind === 'git-portal') {
      if (copyKey === undefined) return tString('fileExplorer.git.copyOutWithoutKey')
      if (moveKey === undefined) return tString('fileExplorer.git.copyOutWithCopyKey', { copyKey })
      return tString('fileExplorer.git.copyOutWithKeys', { copyKey, moveKey })
    }
    return null
  }

  /**
   * Search-results pane copy/cut path: resolve the focused pane's cursor +
   * selection into snapshot paths and feed the paths-by-value clipboard IPCs.
   * Returns the resolved paths and snapshot id so the caller can write a friendly
   * toast, or `null` if the pane isn't a snapshot pane or the snapshot is missing
   * / empty.
   */
  function getSnapshotClipboardPaths(): { paths: string[]; snapshotId: string } | null {
    const focusedVolId = access.getPaneVolumeId(access.getFocusedPane())
    // The snapshot-clip path applies to the search-results namespace. Read the
    // pane's KIND off the capability record rather than a
    // `volumeId === 'search-results'` string compare.
    if (capabilitiesFor(focusedVolId).kind !== 'search-results') return null
    const sourcePaneRef = access.getPaneRef(access.getFocusedPane())
    const snapshotId = snapshotIdFromPanePath(sourcePaneRef?.getCurrentPath() ?? '')
    if (snapshotId === null) return null
    const selectedIndices = sourcePaneRef?.getSelectedIndices() ?? []
    const cursorIndex = sourcePaneRef?.getCursorIndex() ?? 0
    const paths = resolveSnapshotPaths(snapshotId, selectedIndices, cursorIndex)
    if (paths.length === 0) return null
    return { paths, snapshotId }
  }

  /**
   * Puts `paths` on the clipboard and says so. Files on a server or a phone (and on a share kept
   * inside Cmdr) go by their volume, in Cmdr's own format: no other app can open their paths, so
   * the toast says where they paste. ❗ The volume AND the path tell them apart
   * (`rowIsOnPhoneOrServer`), ❌ neither alone: a phone's rows over MTP read `/Documents`, which
   * would name this computer's own folder, and a share kept inside Cmdr is an ordinary `smb`
   * volume whose rows read `smb-in-app://…`.
   */
  async function putOnClipboard(intent: 'copy' | 'cut', volumeId: string, paths: string[]): Promise<void> {
    const withinCmdr = paths.some((path) => rowIsOnPhoneOrServer(volumeId, path))
    let count: number
    if (withinCmdr) {
      const write = intent === 'copy' ? copyRemotePathsToClipboard : cutRemotePathsToClipboard
      count = await write(volumeId, paths)
    } else {
      const write = intent === 'copy' ? copyPathsToClipboard : cutPathsToClipboard
      count = await write(paths)
    }
    const counts = { countText: formatNumber(count), count }
    let message: string
    if (intent === 'copy') {
      message = withinCmdr
        ? tString('fileExplorer.clipboard.copiedWithinCmdr', counts)
        : tString('fileExplorer.clipboard.copied', counts)
    } else {
      message = withinCmdr
        ? tString('fileExplorer.clipboard.cutReadyWithinCmdr', counts)
        : tString('fileExplorer.clipboard.cutReady', counts)
    }
    addToast(message, { level: 'info', id: COPY_TOAST_ID })
    saidReadyToMove = intent === 'cut'
  }

  /** Copies or cuts the selected files (or the cursor's) to the system clipboard. */
  async function takeToClipboard(intent: 'copy' | 'cut'): Promise<void> {
    // ❗ A refusal takes the message's place, and a later paste mustn't take that down.
    saidReadyToMove = false
    try {
      // Search-results pane: its rows are absolute paths on the volume its search covered, and
      // there's no backend listing to ask.
      const snapshotClip = getSnapshotClipboardPaths()
      if (snapshotClip) {
        await putOnClipboard(intent, getSnapshot(snapshotClip.snapshotId)?.volumeId ?? '', snapshotClip.paths)
        return
      }

      const state = getClipboardPaneState()
      if (!state) return
      if (refusedAsSource(state)) return

      const copyOutHint = routedCopyOutHint(state.volumeId, state.path)
      if (copyOutHint) {
        addToast(copyOutHint, { level: 'info', id: COPY_TOAST_ID })
        return
      }

      const paths = await readClipboardSourcePaths(state)
      if (paths) await putOnClipboard(intent, state.volumeId, paths)
    } catch (error) {
      reportClipboardFailure(intent === 'copy' ? 'Clipboard copy' : 'Clipboard cut', error)
    }
  }

  const copyToClipboard = () => takeToClipboard('copy')
  const cutToClipboard = () => takeToClipboard('cut')

  /**
   * The no-file-URLs branch of paste: gathers the pressed pane's destination
   * state and runs `pasteClipboardContentAsFile` (create a file from text/image/
   * PDF content, or replicate today's warn toast when nothing is created).
   */
  async function runContentPasteFallback(focused: 'left' | 'right') {
    const paneRef = access.getPaneRef(focused)
    await pasteClipboardContentAsFile({
      volumeId: access.getPaneVolumeId(focused),
      directory: access.getPanePath(focused),
      listingId: paneRef?.getListingId() ?? '',
      hasParent: paneRef?.hasParentEntry() ?? false,
      showHiddenFiles: access.getShowHiddenFiles(),
      paneRef,
      // Paste-as-file feedback describes the focused pane's directory, so tag it.
      originPane: focused,
      onNothingCreated: () =>
        addToastForPane(focused, noFilesOnClipboardMessage(), { level: 'warn', id: PASTE_TOAST_ID }),
    })
  }

  /** Pastes files from the system clipboard into the current directory. */
  async function pasteFromClipboard(forceMove: boolean): Promise<void> {
    try {
      await pendingPressKeys.run({ byPerson: true }, (waiting) => startPaste(forceMove, waiting))
    } catch (error) {
      reportClipboardFailure('Clipboard paste', error)
    }
  }

  /** Whether the pane can't take a paste, after saying why. */
  function refusesPaste(focused: 'left' | 'right', destPath: string): boolean {
    // Shared destination guard (search-results refusal + archive/read-only
    // alert) — the same chain F5/F6 and drag-and-drop run, so pasting into a
    // read-only or archive destination gets the same alert instead of silently
    // queueing a transfer the backend would reject. The dest path drives the
    // archive kind-from-path check. Before the clipboard is read: nothing on it
    // could change the answer.
    const guard = checkTransferDestinationGuard(access.getPaneVolumeId(focused), access.getVolumes(), destPath)
    if (!guard.ok) {
      if (guard.toast) {
        addToastForPane(focused, guard.toast.message, { level: guard.toast.level, id: PASTE_TOAST_ID })
      } else dialogs.showAlert(guard.alert.title, guard.alert.message)
      return true
    }
    return false
  }

  /**
   * A folder on a server or a phone as the dialog names it: the volume as the switcher does, then the folder
   * as the location bar reads it ("Virtual Pixel 9, Cut"). ❌ Never its address, which spells a phone's
   * serial or a server's account. `undefined` for a volume that left the list meanwhile.
   */
  function shownSourceFolder(folder: string, volumeId: string): string | undefined {
    const volumes = access.getVolumes()
    const volume = volumes.find((one) => one.id === volumeId)
    if (!volume) return undefined
    const path = breadcrumbDisplayPath({
      currentPath: folder,
      volumeId,
      volumePath: volume.path,
      userHomePath: '',
      isSearchResultsView: false,
      searchLabel: undefined,
    }).replace(/^\/+/, '')
    const name = deviceVolumeLabel(volume, volumes)
    return path === '' ? name : formatUnitList([name, path])
  }

  /**
   * Opens the move's confirmation on `paths`, even with confirmations skipped. Answers whether it
   * opened. ❗ An Enter pressed while the clipboard was read is dropped with the rest of what was
   * held: it would confirm a move nobody has seen. One pressed as the dialog comes up is the dialog's
   * own to drop (`TransferDialog`'s `doubt`).
   */
  async function askToMove(
    paths: string[],
    source: { volumeId: string; doubt: MoveDoubt },
    dest: PasteDestination,
    waiting: WaitingPress,
  ): Promise<boolean> {
    const sourceVolumeId = source.volumeId
    if (pasteWouldMoveNothing('move', sourceVolumeId, paths, dest)) return false
    const request = { sources: paths, volumeId: sourceVolumeId, action: 'move' as const }
    if (!(await passesHomeFolderGuard(dialogs, request))) return false
    if (!waiting.goOn()) return false
    retireNextStepToast(PASTE_TOAST_ID)
    const props = buildTransferPropsFromDroppedPaths('move', paths, dest.path, dest.pane, dest.volumeId, sourceVolumeId)
    dialogs.showTransfer({
      ...props,
      sourceDisplay: shownSourceFolder(props.sourceFolderPath, sourceVolumeId),
      // Nobody asked the server which of them are folders, and "Move 1 file" over a folder would be untrue.
      fileCount: 0,
      folderCount: 0,
      duplicateFollowUp: 'openRenameEditor',
      initiator: 'user',
      doubt: source.doubt,
    })
    return true
  }

  /** The volume the pasted files sit on and their paths on it, or `null` after saying nobody could tell. */
  async function pastedSources(
    result: ClipboardReadResult,
  ): Promise<{ sourceVolumeId: string; sourcePaths: string[] } | null> {
    // A server's or a phone's files came with their volume, spelled as it stores them.
    if (result.remoteSource) return { sourceVolumeId: result.remoteSource.volumeId, sourcePaths: result.paths }
    // The volume the sources really sit on, resolved through the same seam the
    // drop path runs. Everything keyed on the source volume depends on it: the
    // busy set that keeps Eject disabled while the paste reads off a stick, a
    // DMG, or a mounted share; the operation's lane; the operation log; and the
    // progress dialog's source label. `resolveSourceVolumeId` answers root when
    // the sources span volumes or can't be placed, the honest unknown.
    const sourceVolumeId = await sourceVolumeIdOrToast(result.paths, access.getVolumes(), resolvePathVolume)
    if (sourceVolumeId === null) return null
    // Files copied in Finder carry the macOS kernel mount's spelling, which a
    // direct SMB connection may store another way. Asked once, here, so every
    // step after this (the move-nothing check included) sees the stored one.
    return { sourceVolumeId, sourcePaths: await storedSpellings(sourceVolumeId, result.paths) }
  }

  /** Answers whether a paste started (or made its file), or its dialog opened. */
  async function startPaste(forceMove: boolean, waiting: WaitingPress): Promise<boolean> {
    // Nothing new starts behind a dialog. Paste reaches us from Edit > Paste as
    // well as ⌘V, and a menu item stays clickable whatever is on screen.
    // `operation-start-gate.ts`.
    if (operationStartIsBlocked()) return false

    // The pane as pressed: focus can move, and the pane can navigate, while the clipboard is read.
    const focused = access.getFocusedPane()
    const destPath = access.getPanePath(focused)
    const destVolId = access.getPaneVolumeId(focused)
    if (refusesPaste(focused, destPath)) return false

    const result = await readClipboardFiles()

    if (result.paths.length === 0) {
      // No file URLs on the clipboard. Fall back to the "paste content as a
      // file" flow (gated by `fileOperations.pasteClipboardAsFile`).
      if (!waiting.goOn()) return false
      await runContentPasteFallback(focused)
      return true
    }

    const operationType: TransferOperationType = result.isCut || forceMove ? 'move' : 'copy'
    return pasteFiles(result, operationType, { pane: focused, path: destPath, volumeId: destVolId }, waiting)
  }

  /** The paste of `result`'s files into `dest`. Answers whether it started, or its dialog opened. */
  async function pasteFiles(
    result: ClipboardReadResult,
    operationType: TransferOperationType,
    dest: PasteDestination,
    waiting: WaitingPress,
  ): Promise<boolean> {
    // A server's or a phone's files move unasked only while the clipboard still holds what this
    // running Cmdr put there last. Any other move of them goes through F6's own dialog.
    const remoteSource = result.remoteSource
    if (remoteSource?.moveDoubt && operationType === 'move') {
      return askToMove(result.paths, { volumeId: remoteSource.volumeId, doubt: remoteSource.moveDoubt }, dest, waiting)
    }

    const sources = await pastedSources(result)
    if (sources === null) return false
    const { sourceVolumeId, sourcePaths } = sources

    // A move of items that are ALL already here does nothing at all: no
    // dialog, no transfer, no "Moved 0 files". The clipboard survives, so a
    // paste somewhere that matters still works. A copy takes the opposite
    // route and duplicates them.
    if (pasteWouldMoveNothing(operationType, sourceVolumeId, sourcePaths, dest)) return false

    const sourceFolderPath = getCommonParentPath(sourcePaths)

    // Per-type top-level split for the completion toast ("Copied 1 file and 2
    // folders"). `readClipboardFiles` returns each path's kind. We surface the
    // split only when EVERY flag is known; any `null` (stat failed) drops both
    // counts so the composer falls back to the flattened file-count wording.
    const split = splitClipboardKinds(result.isDirectory, result.paths.length)

    if (!waiting.goOn()) return false
    retireNextStepToast(PASTE_TOAST_ID)
    retireReadyToMove()
    dialogs.startTransferProgress({
      operationType,
      sourcePaths,
      sourceFolderPath,
      // Clipboard files don't belong to a specific pane; pick the opposite as
      // best guess. A wrong guess costs nothing: the settled-transfer tail
      // only clears a selection while the named pane still shows the folder
      // the paste came from (`dialog-state` § "Birth context"), so a pane
      // showing something else is left alone.
      sourcePaneSide: dest.pane === 'left' ? 'right' : 'left',
      destinationPath: dest.path,
      direction: dest.pane === 'left' ? 'left' : 'right',
      previewId: null,
      sourceVolumeId,
      destVolumeId: dest.volumeId,
      fileCount: split?.fileCount,
      folderCount: split?.folderCount,
      // Paste is one of the two gestures that end a single-item duplicate in
      // the rename editor: the user just directed this copy here, so naming the
      // copy is one keystroke sequence away and Esc keeps the generated name.
      duplicateFollowUp: 'openRenameEditor',
      // Pasted again after a stop, the cut goes on from there, asking nothing about what arrived (Rust knows).
      pastesCut: operationType === 'move' && result.isCut,
      // Paste is arg-less and only ever bound to a person's gesture.
      initiator: 'user',
    })

    // The move that ends leaves the clipboard what's left of a cut, in Rust (`clipboard/cut_paste.rs`).
    return true
  }

  return { copyToClipboard, cutToClipboard, pasteFromClipboard, getSnapshotClipboardPaths }
}
