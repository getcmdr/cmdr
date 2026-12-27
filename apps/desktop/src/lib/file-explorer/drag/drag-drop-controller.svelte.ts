import {
  onDragImageSize,
  getHomeFolder,
  onDragModifiers,
  onAppPathDragDrop,
  setSelfDragResolvedOperation,
  type UnlistenFn,
} from '#lib/tauri-commands/index.js'
import { toCanonical } from '#lib/path/canonical.js'
import { tString } from '#lib/intl/messages.svelte.js'
import { toViewportPosition } from './drag-position'
import {
  getIsDraggingFromSelf,
  resetDraggingFromSelf,
  matchesSelfDragFingerprint,
  markAsSelfDrag,
  storeSelfDragFingerprint,
  clearSelfDragFingerprint,
  getSelfDragIdentity,
  clearSelfDragIdentity,
  endSelfDragSession,
} from './drag-drop'
import { resolveDropTarget } from './drop-target-hit-testing'
import { isInvalidSelfDescendantDrop } from './drop-target-validation'
import { pathCrossesArchiveBoundary, pathInsideArchive } from '../pane/volume/archive-paths'
import { isForcedCopyDrag, pickDropOperation, type DropOperation, type ModifierState } from './drop-operation'
import { reportDropReceived, type DropOutcome } from './drag-analytics'
import { askDropChoice } from '#lib/context-menu/window-context-menu.js'
import { convention } from '#lib/platform/index.js'
import { showOverlay, updateOverlay, hideOverlay, type OverlayFileInfo } from './drag-overlay.svelte.js'
import { getCachedCustomFolderIcon, getCachedIcon } from '#lib/icon-cache.js'
import {
  startModifierTracking,
  stopModifierTracking,
  getModifierState,
  setModifiers,
} from '../modifier-key-tracker.svelte'
import { addToast } from '#lib/ui/toast/index.js'
import { nextStepToast, retireNextStepToast } from '#lib/ui/toast/next-step-toast.js'
import { statPathsKinds, storedSpellings, resolvePathVolume, releasePromiseDrop } from '#lib/tauri-commands/index.js'
import {
  buildTransferPropsFromDroppedPaths,
  type TransferDialogPropsData,
} from '../pane/file-operations/transfer-operations'
import type { DuplicateFollowUp } from '../pane/file-operations/duplicate-rename'
import { checkTransferDestinationGuard, resolveSourceVolumeId } from '../pane/file-operations/transfer-entry'
import { createPromiseDropController, type ReceivedDrop } from './promise-drop-controller'
import { canAcceptDrag, emptyDropOutcome } from './promise-drop'
import { operationStartIsBlocked } from '../pane/file-operations/operation-start-gate'
import { passesHomeFolderGuard } from '../pane/navigate/home-folder-guard'
import type { SelfDragIdentity } from './drag-drop'
import type { PathVolumeResolution } from '#lib/tauri-commands/index.js'
import type { PaneAccess } from '../pane/pane-access'
import {
  queuedForTransfer,
  type HeldPress,
  type PendingPressKeys,
  type WaitingPress,
} from '../pane/file-operations/pending-press-keys'
import type { createDialogState } from '../pane/dialogs/dialog-state.svelte'
import type { DragAutoScrollFrameResult } from './drag-auto-scroll'
import { lastName } from '#lib/path/grammar.js'
import { shownName } from '#lib/path/escape.js'

type DialogState = ReturnType<typeof createDialogState>
type ResolvedDropTarget = ReturnType<typeof resolveDropTarget>

/**
 * A drop never opens the rename editor, even when it duplicates one item in the
 * folder that item already lived in.
 *
 * A drag ends with the mouse, and pulling focus into a text field on
 * mouse-release is the wrong shape for a gesture the hand is still finishing.
 * Paste and F5 are the two that do; the reasoning per gesture lives in
 * `file-operations/transfer/DETAILS.md` § "One transfer entry seam".
 */
const DROP_DUPLICATE_FOLLOW_UP: DuplicateFollowUp = 'nothing'

export interface DragDropControllerDeps {
  access: PaneAccess
  dialogs: DialogState
  /** Holds what the person presses between a drop and its dialog, as for F5. */
  pendingPressKeys: PendingPressKeys
  /** Live reference to the pane-wrapper element record, used for hit-testing. */
  getPaneWrapperEls: () => Record<'left' | 'right', HTMLDivElement | undefined>
  /**
   * Resolves a path to its containing volume (backend `resolve_path_volume`),
   * the fallback when a dropped path matches no registered volume root. Injected
   * so the controller stays headless-testable; defaults to the real command.
   */
  resolvePathVolume?: (path: string) => Promise<PathVolumeResolution>
  /** The user's home folder, for a `~` pane path; injected for the same reason. Defaults to the backend's app-path spelling (`getHomeFolder`). */
  homeDir?: () => Promise<string>
}

/**
 * Owns the native drag-and-drop band lifted out of `DualPaneExplorer`: the
 * drop-target highlight state, the ten drag handlers, the three Tauri drag
 * listeners (`onDragDropEvent`, `drag-image-size`, `drag-modifiers`), and the
 * folder-highlight `$effect`.
 *
 * The `$effect` is created synchronously in this factory body (the
 * `initListingDiffSync` pattern, landmine L3) so it lands in the component's
 * effect-tracking context; it must NOT be moved into `init()` or `onMount`.
 * `init()` registers the three async listeners and is called from the
 * component's `onMount`; `cleanup()` unsubscribes them and stops modifier
 * tracking, called from `onDestroy`.
 *
 * The self-drag fingerprint dance, the leave-vs-drop cleanup asymmetry, the
 * `pushSelfDragOpIfChanged` dedupe, and the `externalDragHasLargeImage`
 * suppression all moved verbatim — they encode hard-won native-drag behavior.
 */
export function createDragDropController(deps: DragDropControllerDeps) {
  const { access, dialogs, pendingPressKeys, getPaneWrapperEls } = deps
  const resolveVolumeForPath = deps.resolvePathVolume ?? resolvePathVolume

  // A pane can sit at `~` (a first run, the Home shortcut), which no volume root matches, so the
  // drop rules compare its spelled-out path. Empty until it lands: `~` stays as is meanwhile.
  let home = ''
  ;(deps.homeDir ?? getHomeFolder)()
    .then((dir) => {
      // eslint-disable-next-line cmdr/no-raw-path-arithmetic -- the home folder is never a volume root, so its trailing slash can go
      home = dir.endsWith('/') ? dir.slice(0, -1) : dir
    })
    .catch(() => undefined)

  // Drag image size from the source app (macOS only, via swizzle).
  // If the source provides a large preview (like Finder), we suppress our overlay.
  const smallDragImageThreshold = 32
  let externalDragHasLargeImage = false

  // Drop target highlight state: which pane (if any) is the active drop target
  let dropTargetPane = $state<'left' | 'right' | null>(null)

  // Folder-level drop target state: when hovering over a directory row
  let dropTargetFolderPath = $state<string | null>(null)
  let dropTargetFolderEl = $state<HTMLElement | null>(null)

  // Paths being dragged for the current drag session. Captured on drag-enter,
  // cleared on drag-leave/drop. Used to block dropping onto the source itself
  // or into one of its descendants.
  let currentDragSourcePaths: string[] = []

  // Last cursor position seen during the current drag. Used to re-run handleDragOver
  // when the modifier state changes without a mouse move (so the OS "+" badge can
  // update via setSelfDragResolvedOperation even when the cursor is still), and
  // after auto-scroll reveals a different row under a stationary cursor.
  let lastDragPosition: { x: number; y: number } | null = null

  // Last resolved op pushed to the native side. Dedupe for IPC traffic.
  let lastPushedSelfDragOp: 'move' | 'copy' | 'none' | null = null

  let dragAutoScrollPane: 'left' | 'right' | null = null
  let dragAutoScrollPosition: { x: number; y: number } | null = null
  let dragAutoScrollFrame: number | null = null
  let lastAutoScrollTimestamp: number | null = null

  let unlistenDragDrop: UnlistenFn | undefined
  let unlistenDragImageSize: UnlistenFn | undefined
  let unlistenDragModifiers: UnlistenFn | undefined

  // Drops from other apps that hand over promises, not files (a browser image).
  // Their files arrive after wry's drop, then take the normal Copy path below.
  const promiseDrops = createPromiseDropController({
    openTransfer: (drop: ReceivedDrop) => {
      void handleFileDrop(drop.paths, drop.target.pane, drop.target.folderPath, 'copy', undefined, {
        dropId: drop.dropId,
        sourceDisplay: drop.sourceDisplay,
      })
    },
  })

  const inactiveAutoScrollResult: DragAutoScrollFrameResult = { active: false, scrolled: false }

  /**
   * Handles a file drop onto a target pane by opening the transfer confirmation
   * dialog.
   *
   * Runs the SHARED operation-start gate (`operationStartIsBlocked`) first: a drop
   * is one more way to start a file operation, so it's refused while a dialog is
   * on screen exactly as F5, paste, the native menu, and the MCP tools are. The
   * drag lifecycle has already been torn down by the time we get here, so the
   * refusal is the whole response: a toast, and no confirmation stacked under
   * what the user is reading.
   *
   * Then the SHARED destination guard (`checkTransferDestinationGuard`) —
   * the same chain F5/F6 and paste run — so dropping onto a read-only volume
   * shows the same "Read-only device" alert (a drop must hit the same read-only
   * guard F5 does) instead of silently opening a copy dialog that the backend
   * would later reject.
   *
   * Source identity (two paths):
   *
   * - **In-app self-drag** (`recordedIdentity` set): the source volume id AND the
   *   source paths come from app state recorded at drag start — NOT from the
   *   pasteboard-derived `paths`. This is the only correct source for MTP, whose
   *   volume-relative paths (`/photos/sunset.jpg`) round-trip through wry's drop
   *   event looking exactly like local absolute paths, defeating the resolver.
   *   (Direct SMB paths are absolute `/Volumes/…` mount paths and would resolve
   *   either way; it takes this path for consistency.) The kind probe is
   *   skipped: a relative path can't be stat'd locally (it would either
   *   all-unknown or, worse, coincidentally stat a same-named local path), so we
   *   use the approximate count shape — honest beats half-right.
   * - **External drop** (`recordedIdentity` absent): the dropped `paths` are
   *   genuine local absolute paths from Finder et al. We resolve the REAL source
   *   volume via `resolveSourceVolumeId` (frontend longest-prefix, backend
   *   fallback, honest-unknown default) so an MTP→local / local→MTP drop stats
   *   the right volume and the dialog's byte/file/dir counters fill (a wrong
   *   source volume id makes the preview report zeros). The top-level kind probe
   *   (`statPathsKinds`) runs in one batched IPC so the dialog and completion
   *   toast report the real file/folder split; it degrades to all-unknown on a
   *   slow mount, so it never blocks the drop.
   * - **Promised drop** (`promised` set): files another app handed over into a
   *   drop folder (`promise-drop-controller.ts`). They take the external path,
   *   and the dialog shows `promised.sourceDisplay` instead of the folder. Every
   *   refusal below lets the folder go; a started copy owns it from there
   *   (`src-tauri/src/drop_in/CLAUDE.md`).
   */
  async function handleFileDrop(
    paths: string[],
    targetPane: 'left' | 'right',
    targetFolderPath?: string,
    operation: DropOperation = 'copy',
    recordedIdentity?: SelfDragIdentity,
    promised?: { dropId: string; sourceDisplay: string },
  ) {
    const opened = await pendingPressKeys.run({ byPerson: true, opens: 'transfer' }, (waiting) =>
      openDropTransfer(paths, targetPane, targetFolderPath, operation, recordedIdentity, promised, waiting),
    )
    if (!opened && promised) void releasePromiseDrop(promised.dropId)
  }

  /**
   * What the dialog gets on top of the transfer: what the person pressed since the drop, or a
   * promised drop's own facts. Promised files land whenever the other app is done, so a key
   * pressed then answers nothing here. Nor does it offer Extract: an operation per archive would
   * share one temp folder, which goes with the first that ends.
   */
  function dropExtras(
    held: HeldPress,
    promised: { dropId: string; sourceDisplay: string } | undefined,
  ): Partial<TransferDialogPropsData> {
    return promised
      ? { sourceDisplay: promised.sourceDisplay, promiseDropId: promised.dropId, extractable: undefined }
      : queuedForTransfer(held)
  }

  /** {@link handleFileDrop}'s body. Returns whether the dialog opened. */
  async function openDropTransfer(
    paths: string[],
    targetPane: 'left' | 'right',
    targetFolderPath: string | undefined,
    operation: DropOperation,
    recordedIdentity: SelfDragIdentity | undefined,
    promised: { dropId: string; sourceDisplay: string } | undefined,
    waiting: WaitingPress,
  ): Promise<boolean> {
    // For a recorded self-drag, the source paths come from app state, never the
    // pasteboard. The dropped `paths` are only used for hit-testing upstream.
    const sourcePaths = recordedIdentity?.sourcePaths ?? paths
    if (sourcePaths.length === 0) return false

    if (operationStartIsBlocked()) return false

    const destVolId = access.getPaneVolumeId(targetPane)
    // The real drop target: a hovered folder row (`targetFolderPath`, which can be
    // a `.zip` row or a folder inside an open archive) else the pane's own path.
    // It drives the archive kind-from-path check, so dropping ONTO a zip or INTO
    // an open archive is refused up front.
    const destPath = targetFolderPath ?? access.getPanePath(targetPane)

    const guard = checkTransferDestinationGuard(destVolId, access.getVolumes(), destPath)
    if (!guard.ok) {
      if (guard.toast) addToast(guard.toast.message, { level: guard.toast.level, id: 'transfer-destination-refused' })
      else dialogs.showAlert(guard.alert.title, guard.alert.message)
      return false
    }

    // A move of the person's own home folder (or a folder holding it) is refused in
    // place of its dialog, so no confirm UI ever shows for it (`home-folder-guard.ts`).
    const refusedForHome = async (volumeId: string, sources: string[]): Promise<boolean> =>
      operation === 'move' && !(await passesHomeFolderGuard(dialogs, { sources, volumeId, action: 'move' }))

    if (recordedIdentity) {
      if (await refusedForHome(recordedIdentity.sourceVolumeId, sourcePaths)) return false
      const held = waiting.goOn()
      if (!held) return false
      // In-app self-drag: trust the recorded identity wholesale; skip the
      // resolver and the local kind probe (a volume-relative path can't be
      // stat'd here). The approximate count shape is the honest fallback.
      retireNextStepToast('drop-refused')
      dialogs.showTransfer({
        ...buildTransferPropsFromDroppedPaths(
          operation,
          sourcePaths,
          destPath,
          targetPane,
          destVolId,
          recordedIdentity.sourceVolumeId,
          undefined,
        ),
        duplicateFollowUp: DROP_DUPLICATE_FOLLOW_UP,
        initiator: 'user',
        ...queuedForTransfer(held),
      })
      return true
    }

    const sourceVolumeId = await resolveSourceVolumeId(sourcePaths, access.getVolumes(), resolveVolumeForPath)

    let isDirectoryFlags: (boolean | null)[] | undefined
    try {
      isDirectoryFlags = await statPathsKinds(sourcePaths)
    } catch {
      // Stat failed entirely — leave flags undefined so the builder uses the
      // approximate shape rather than blocking the drop on the error.
      isDirectoryFlags = undefined
    }

    // Finder spells the paths the way the macOS kernel mount does, which a
    // direct SMB connection may store another way. Asked once, here, so the
    // scan, the transfer, and its journal all carry the volume's own spelling.
    const storedPaths = await storedSpellings(sourceVolumeId, sourcePaths)
    if (await refusedForHome(sourceVolumeId, storedPaths)) return false
    const held = waiting.goOn()
    if (!held) return false

    retireNextStepToast('drop-refused')
    dialogs.showTransfer({
      ...buildTransferPropsFromDroppedPaths(
        operation,
        storedPaths,
        destPath,
        targetPane,
        destVolId,
        sourceVolumeId,
        isDirectoryFlags,
      ),
      duplicateFollowUp: DROP_DUPLICATE_FOLLOW_UP,
      initiator: 'user',
      ...dropExtras(held, promised),
    })
    return true
  }

  /** Extracts the last path component as a display name. */
  function extractFolderName(path: string): string {
    return lastName(path) || path
  }

  /**
   * Builds overlay file infos from drag paths. For a drag of ours, a row's kind and icon come from
   * what the pane recorded at drag start; the names are always the dragged paths' own.
   */
  function buildOverlayFileInfos(paths: string[]): OverlayFileInfo[] {
    const ownInfos = getIsDraggingFromSelf() ? (getSelfDragIdentity()?.fileInfos ?? []) : []

    return paths.slice(0, 20).map((p) => {
      const name = p.split('/').pop() || p
      const own = ownInfos.find((info) => info.name === name)
      if (own) {
        const customIcon = own.isDirectory ? getCachedCustomFolderIcon(p) : undefined
        return {
          name: shownName(name),
          iconUrl: customIcon ?? getCachedIcon(own.iconId),
          isDirectory: own.isDirectory,
        }
      }
      // Another app's file, or a row the pane hadn't loaded: the name is all there is.
      const ext = name.includes('.') ? name.split('.').pop() || '' : ''
      const iconUrl = ext ? getCachedIcon(`ext:${ext}`) : undefined
      return { name, iconUrl, isDirectory: false }
    })
  }

  /** Resolves the target display name for the overlay action line. */
  function resolveTargetDisplayName(
    resolved: ReturnType<typeof resolveDropTarget>,
    folderPath: string | null,
  ): string | null {
    if (!resolved) return null
    if (resolved.type === 'folder' && folderPath) {
      return extractFolderName(folderPath)
    }
    if (resolved.type === 'pane') {
      return extractFolderName(access.getPanePath(resolved.paneId))
    }
    return null
  }

  /** Called on drag enter to initialize the overlay with file infos. */
  function handleDragEnter(paths: string[], position: { x: number; y: number }) {
    // Skip the overlay when an external drag has a large source image (like Finder's preview).
    // Self-drags always show the overlay (the OS drag image is transparent inside the window).
    const suppressOverlay = externalDragHasLargeImage && !getIsDraggingFromSelf()
    if (!suppressOverlay) {
      const overlayInfos = buildOverlayFileInfos(paths)
      showOverlay(overlayInfos, paths.length)
    }
    startModifierTracking()
    handleDragOver(position)
  }

  /**
   * Resolves the effective target path for a drop target (folder path or pane's current path),
   * spelled the way the dragged paths are: a `~` pane path from the home folder, or the volume
   * match (Move vs. Copy) and the descendant guard would compare two spellings of one folder.
   */
  function targetPathOf(resolved: ReturnType<typeof resolveDropTarget>): string | null {
    if (!resolved) return null
    if (resolved.type === 'folder') return resolved.path
    const panePath = access.getPanePath(resolved.paneId)
    if (!home || !panePath.startsWith('~')) return panePath
    try {
      return toCanonical(panePath, home)
    } catch {
      return panePath
    }
  }

  function scheduleDragAutoScroll() {
    if (dragAutoScrollFrame !== null) return
    if (typeof requestAnimationFrame !== 'function') return
    dragAutoScrollFrame = requestAnimationFrame(runDragAutoScrollFrame)
  }

  function stopDragAutoScroll() {
    if (dragAutoScrollFrame !== null && typeof cancelAnimationFrame === 'function') {
      cancelAnimationFrame(dragAutoScrollFrame)
    }
    dragAutoScrollPane = null
    dragAutoScrollPosition = null
    dragAutoScrollFrame = null
    lastAutoScrollTimestamp = null
  }

  function updateDragAutoScrollTarget(paneId: 'left' | 'right' | null, position: { x: number; y: number }) {
    if (!paneId) {
      stopDragAutoScroll()
      return
    }
    if (dragAutoScrollPane !== paneId) {
      lastAutoScrollTimestamp = null
    }
    dragAutoScrollPane = paneId
    dragAutoScrollPosition = position
    scheduleDragAutoScroll()
  }

  function runDragAutoScrollFrame(timestamp: number) {
    dragAutoScrollFrame = null
    const paneId = dragAutoScrollPane
    const position = dragAutoScrollPosition
    if (!paneId || !position) {
      stopDragAutoScroll()
      return
    }

    const elapsedMs =
      lastAutoScrollTimestamp === null ? 16.67 : Math.min(50, Math.max(0, timestamp - lastAutoScrollTimestamp))
    lastAutoScrollTimestamp = timestamp

    const result = access.getPaneRef(paneId)?.autoScrollDuringDrag(position, elapsedMs) ?? inactiveAutoScrollResult
    if (result.scrolled && lastDragPosition) {
      handleDragOver(lastDragPosition, { updateAutoScroll: false })
    }
    if (result.active) {
      scheduleDragAutoScroll()
    } else {
      stopDragAutoScroll()
    }
  }

  function isSamePaneSelfDrop(resolved: ResolvedDropTarget): boolean {
    return resolved?.type === 'pane' && getIsDraggingFromSelf() && resolved.paneId === access.getFocusedPane()
  }

  /**
   * True when a background drop inside the pane the drag started in does nothing.
   * An aborted drag lands exactly there and is common, so a plain one stays
   * silent, the way Finder does; an Option-held drag is a deliberate duplicate in
   * place and goes through. Keyed on the FORCED copy, never on the resolved
   * operation: Copy is also what `pickDropOperation` falls back to when the
   * source volume can't be resolved, and that must not turn a slip into a copy.
   * The three cases and why: `./DETAILS.md`.
   */
  function isSamePaneNoOpDrop(resolved: ResolvedDropTarget, modifiers: ModifierState): boolean {
    return !isForcedCopyDrag(modifiers) && isSamePaneSelfDrop(resolved)
  }

  function canDropOnResolvedTarget(
    resolved: ResolvedDropTarget,
    isInvalidSelfDrop: boolean,
    modifiers: ModifierState,
  ): boolean {
    return resolved !== null && !isSamePaneNoOpDrop(resolved, modifiers) && !isInvalidSelfDrop
  }

  function updateDropTargetState(resolved: ResolvedDropTarget, isInvalidSelfDrop: boolean, modifiers: ModifierState) {
    if (isInvalidSelfDrop) {
      clearDropTargets()
      return
    }
    if (resolved?.type === 'folder') {
      dropTargetPane = null
      dropTargetFolderPath = resolved.path
      dropTargetFolderEl = resolved.element
      return
    }
    if (resolved?.type === 'pane') {
      dropTargetPane = isSamePaneNoOpDrop(resolved, modifiers) ? null : resolved.paneId
      dropTargetFolderPath = null
      dropTargetFolderEl = null
      return
    }
    clearDropTargets()
  }

  /** Updates drop-target highlights and overlay as the cursor moves during a drag. */
  function handleDragOver(position: { x: number; y: number }, options: { updateAutoScroll?: boolean } = {}) {
    lastDragPosition = position
    const paneWrapperEls = getPaneWrapperEls()
    const resolved = resolveDropTarget(position.x, position.y, paneWrapperEls.left, paneWrapperEls.right)
    if (options.updateAutoScroll !== false) {
      updateDragAutoScrollTarget(resolved?.paneId ?? null, position)
    }

    // Block drops onto the source itself or into one of its descendants.
    const effectiveTarget = targetPathOf(resolved)
    // A drag carrying nothing droppable (plain text, a bare link) lights nothing
    // up: same treatment as a drop onto its own source.
    const isInvalidSelfDrop =
      !canAcceptDrag(promiseDrops.payloadKind()) ||
      (effectiveTarget !== null && isInvalidSelfDescendantDrop(effectiveTarget, currentDragSourcePaths))
    // One modifier read for the highlight, the overlay, and the resolved op, so
    // the highlight can only promise what `handleDrop` will actually do.
    const modifiers = getModifierState()
    updateDropTargetState(resolved, isInvalidSelfDrop, modifiers)

    const canDrop = canDropOnResolvedTarget(resolved, isInvalidSelfDrop, modifiers)
    const targetName = resolveTargetDisplayName(resolved, dropTargetFolderPath)
    // The same source `handleDrop` reads, so the label can only promise what the drop runs.
    const operation = pickDropOperation({
      ...dropSource(getIsDraggingFromSelf() ? consumableSelfDragIdentity() : undefined, currentDragSourcePaths),
      ...dropTarget(effectiveTarget),
      volumes: access.getVolumes(),
      modifiers,
    })

    updateOverlay(position.x, position.y, targetName, canDrop, operation)

    pushSelfDragOpIfChanged(canDrop ? operation : 'none')
  }

  /**
   * Pushes the resolved op to the native side so the OS-drawn feedback tracks reality: on macOS
   * the "+" copy badge of a self-drag (Copy → +, Move → no badge; `none` is ignored there), on
   * Windows the drop target's cursor for every drag (Copy, Move, or the no-drop cursor). Deduped
   * via `lastPushedSelfDragOp` to keep IPC traffic to op transitions only.
   */
  function pushSelfDragOpIfChanged(operation: 'move' | 'copy' | 'none') {
    if (operation === lastPushedSelfDragOp) return
    lastPushedSelfDragOp = operation
    void setSelfDragResolvedOperation(operation)
  }

  /**
   * Handles the drop event: resolves the target and opens the transfer dialog. `rightButton`: the
   * right mouse button carried it, so it asks Copy or Move first where the platform does.
   */
  function handleDrop(paths: string[], position: { x: number; y: number }, rightButton = false) {
    const paneWrapperEls = getPaneWrapperEls()
    const resolved = resolveDropTarget(position.x, position.y, paneWrapperEls.left, paneWrapperEls.right)
    const effectiveTarget = targetPathOf(resolved)

    // For our own in-flight drag, the source identity comes from app state — the
    // volume the user dragged FROM and the paths as that volume knows them — not
    // the lossy pasteboard round-trip. Tied to the existing self-drag flag, NOT a
    // parallel detection: a genuine external drop has no in-flight self-drag, so
    // its (real, local) paths flow through the resolver path below.
    //
    // We only trust a recorded identity whose `sourceVolumeId` is a REGISTERED
    // backend-real volume (present in `getVolumes()`). That excludes the
    // search-results virtual volume — its drags carry real absolute paths that
    // span volumes, with no single dispatchable source id, so the resolver (which
    // matches each absolute path to its real volume) is the correct path. This is
    // a registry-membership check, not a virtual-id string compare.
    const recordedIdentity = getIsDraggingFromSelf() ? consumableSelfDragIdentity() : undefined

    // Read modifiers BEFORE stopping the tracker (which resets state).
    // Same source-of-truth as the overlay (`handleDragOver`) so the displayed
    // operation, and the same-pane verdict, match what we actually run.
    const modifiers = getModifierState()
    const operation = pickDropOperation({
      ...dropSource(recordedIdentity, paths),
      ...dropTarget(effectiveTarget),
      volumes: access.getVolumes(),
      modifiers,
    })

    clearDropTargets()
    stopDragAutoScroll()
    hideOverlay()
    stopModifierTracking()

    // Every arm below reports, refusals included. A drop that lands nowhere feels
    // identical to one that works, so a transfer-only count would show a smoothly
    // working feature while people keep missing the target. `origin` is what makes
    // drag readable as an INPUT PATH: `file_transfer_completed` can't say how an
    // operation was started, because by the time it settles nothing remembers.
    const origin = recordedIdentity ? 'self' : 'external'
    const report = (outcome: DropOutcome) => {
      reportDropReceived(origin, outcome, operation, paths.length)
    }

    // An external drop with no paths: file promises (a browser image), whose files
    // arrive later, or nothing usable at all. Never a `transfer` here.
    if (paths.length === 0 && !recordedIdentity) {
      handleEmptyExternalDrop(resolved, report)
      return
    }

    if (!resolved) {
      report('noTarget')
      return
    }
    const targetPane = resolved.paneId
    if (isSamePaneNoOpDrop(resolved, modifiers)) {
      report('samePane')
      return
    }

    // Guard against drops onto the source itself or into its descendants. Uses
    // the recorded source paths for a self-drag (the pasteboard paths may be
    // volume-relative), else the dropped paths.
    const guardPaths = recordedIdentity?.sourcePaths ?? paths
    if (effectiveTarget !== null && isInvalidSelfDescendantDrop(effectiveTarget, guardPaths)) {
      report('selfDescendant')
      return
    }

    const folderPath = resolved.type === 'folder' ? resolved.path : undefined
    const transfer = (op: 'move' | 'copy') => {
      reportDropReceived(origin, 'transfer', op, paths.length)
      void handleFileDrop(paths, targetPane, folderPath, op, recordedIdentity)
    }
    // A right-button drop asks first where the platform does (Explorer's Copy here, Move here,
    // Cancel), offering the keys' and volumes' answer first. The identity is consumed above, so
    // the resets the drop runs meanwhile can't take it.
    if (rightButton && convention('rightDrag') === 'asksOnDrop') {
      void askDropChoice(position, operation).then((choice) => {
        if (choice === null) report('cancelled')
        else transfer(choice === 'noMenu' ? operation : choice)
      })
      return
    }
    transfer(operation)
  }

  /** An external drop holding a path no app path names (#1311): left whole and the person told,
   * ❌ never a transfer of the rest, which would quietly copy fewer items than were dragged. */
  function refuseUncrossedDrop(itemCount: number) {
    clearDropTargets()
    stopDragAutoScroll()
    hideOverlay()
    stopModifierTracking()
    reportDropReceived('external', 'nothingUsable', 'copy', itemCount)
    addToast(tString('fileExplorer.drop.uncrossedPaths'), { level: 'warn', ...nextStepToast('drop-refused') })
  }

  /**
   * An external drop that carried no paths. A promise drop (a browser image) hands
   * its target to `promiseDrops`, which opens the Copy dialog once the files land
   * (or lets them go when it hit no target); anything else had nothing usable.
   */
  function handleEmptyExternalDrop(resolved: ResolvedDropTarget, report: (outcome: DropOutcome) => void) {
    const outcome = emptyDropOutcome(promiseDrops.payloadKind())
    report(resolved ? outcome : 'noTarget')
    if (outcome !== 'promise') return
    promiseDrops.dropped(
      resolved ? { pane: resolved.paneId, folderPath: resolved.type === 'folder' ? resolved.path : undefined } : null,
    )
  }

  /**
   * What `pickDropOperation` reads of the drag's source, for the overlay and the drop alike: the
   * path that names its volume ([`operationSourcePath`]), and whether an item sits inside an
   * archive, judged by the recorded paths of a self-drag (a pasteboard path of an archive entry
   * names no archive).
   */
  function dropSource(
    recordedIdentity: SelfDragIdentity | undefined,
    paths: string[],
  ): { sourcePath: string | null; sourceInsideArchive: boolean } {
    const sourcePaths = recordedIdentity?.sourcePaths ?? paths
    return {
      sourcePath: operationSourcePath(recordedIdentity, paths),
      sourceInsideArchive: sourcePaths.some(pathInsideArchive),
    }
  }

  /**
   * What `pickDropOperation` reads of the drop's target: its path, and whether it lands in an
   * archive, onto the archive's own row or anywhere inside it (the wide check, since a drop onto
   * `backup.zip` adds to it).
   */
  function dropTarget(targetPath: string | null): { targetPath: string | null; targetInsideArchive: boolean } {
    return { targetPath, targetInsideArchive: targetPath !== null && pathCrossesArchiveBoundary(targetPath) }
  }

  /**
   * The source path fed to `pickDropOperation` (move-vs-copy). For a recorded
   * self-drag the pasteboard path may be volume-relative (MTP), which can't be
   * matched to a volume root, so we use the recorded source volume's ROOT path
   * instead — that's what makes a same-volume MTP move resolve to Move, not
   * Copy. Otherwise the first dropped path.
   */
  function operationSourcePath(recordedIdentity: SelfDragIdentity | undefined, paths: string[]): string | null {
    const firstPath = paths.at(0) ?? null
    if (recordedIdentity) {
      return access.getVolumes().find((v) => v.id === recordedIdentity.sourceVolumeId)?.path ?? firstPath
    }
    return firstPath
  }

  /**
   * The recorded self-drag identity to consume, or undefined when there's none
   * to trust. We trust it only when its `sourceVolumeId` is a REGISTERED
   * backend-real volume: that's what makes the MTP self-drag correct (a real
   * volume + volume-relative paths). A search-results pane records the volume its
   * rows live on (`SearchSnapshot.volumeId`), so its drag is trusted the same way
   * while that volume is registered, and falls through to the resolver once it
   * isn't (a phone unplugged under an open results pane). A registry-membership
   * check, not a string compare.
   */
  function consumableSelfDragIdentity(): SelfDragIdentity | undefined {
    const identity = getSelfDragIdentity()
    if (!identity) return undefined
    const isRegisteredVolume = access.getVolumes().some((v) => v.id === identity.sourceVolumeId)
    return isRegisteredVolume ? identity : undefined
  }

  /** Clears all drop target highlight state and hides overlay. */
  function clearDropTargets() {
    dropTargetPane = null
    dropTargetFolderPath = null
    dropTargetFolderEl = null
  }

  // Manage folder drop-target highlight class imperatively (elements live in child components).
  // Created synchronously in the factory body (L3) so it lands in the component's
  // effect-tracking context — NOT in init() / onMount.
  $effect(() => {
    const el = dropTargetFolderEl
    if (el) {
      el.classList.add('folder-drop-target')
      return () => {
        el.classList.remove('folder-drop-target')
      }
    }
  })

  /** Registers the three native-drag Tauri listeners. Called from the component's `onMount`. */
  async function init(): Promise<void> {
    await promiseDrops.init()

    // Listen for drag image size from native swizzle (macOS).
    // Fires before the Tauri drag enter event, so the flag is ready when handleDragEnter runs.
    unlistenDragImageSize = await onDragImageSize((payload) => {
      const { width, height } = payload
      externalDragHasLargeImage = width > smallDragImageThreshold || height > smallDragImageThreshold
    })

    // Listen for native modifier key state during drags (macOS).
    // [NSEvent modifierFlags] works even when the webview doesn't have keyboard focus.
    unlistenDragModifiers = await onDragModifiers((payload) => {
      setModifiers(payload)
      // Re-evaluate the resolved op (and overlay action line) on modifier change
      // without a mouse move. Otherwise the OS "+" badge wouldn't update until
      // the cursor moves, lagging the user's intent.
      if (lastDragPosition !== null) {
        handleDragOver(lastDragPosition)
      }
    })

    // Register drag-and-drop target handler for external and pane-to-pane drops.
    // Its `paths` arrive as app paths: the OS's native `C:\…` crosses at the door (#1311).
    unlistenDragDrop = await onAppPathDragDrop((event) => {
      const { type } = event
      if (type === 'enter') {
        const paths = event.paths
        // Re-entry detection: if not currently flagged as self-drag but
        // fingerprint matches, restore the flag before any highlight logic
        if (!getIsDraggingFromSelf() && matchesSelfDragFingerprint(paths)) {
          markAsSelfDrag()
        }
        // On first entry of a self-drag, store fingerprint for re-entry detection
        if (getIsDraggingFromSelf() && !matchesSelfDragFingerprint(paths)) {
          storeSelfDragFingerprint(paths)
        }
        // Every enter pushes its first op afresh: the last drag's may not hold natively.
        lastPushedSelfDragOp = null
        currentDragSourcePaths = paths
        handleDragEnter(paths, toViewportPosition(event.position))
      } else if (type === 'over') {
        handleDragOver(toViewportPosition(event.position))
      } else if (type === 'drop') {
        // `handleDrop` consumes the recorded self-drag identity (if any) while
        // the self-drag flag is still set, BEFORE the resets below clear it. Only an
        // external drop's paths can fail to cross (a self-drag's come from app state).
        if (event.refused > 0 && !getIsDraggingFromSelf()) {
          refuseUncrossedDrop(event.paths.length + event.refused)
        } else {
          handleDrop(event.paths, toViewportPosition(event.position), event.rightButton === true)
        }
        resetDraggingFromSelf()
        clearSelfDragFingerprint()
        // Terminal: a new drag re-records its own identity. Cleared here (not on
        // 'leave') so a self-drag that exits and re-enters the window keeps its
        // identity for the eventual in-window drop — same lifecycle as the
        // fingerprint. On 'leave' the self-drag flag is reset, so a lingering
        // record can't be consumed unless re-entry restores the flag.
        clearSelfDragIdentity()
        void endSelfDragSession()
        promiseDrops.endDrag()
        externalDragHasLargeImage = false
        currentDragSourcePaths = []
        lastDragPosition = null
        lastPushedSelfDragOp = null
      } else {
        // 'leave': cursor left the window or drag was cancelled
        clearDropTargets()
        stopDragAutoScroll()
        hideOverlay()
        stopModifierTracking()
        resetDraggingFromSelf()
        // Do NOT call endSelfDragSession() here; the native swizzle needs
        // SELF_DRAG_ACTIVE + rich image path to swap images on window exit.
        // State is cleaned up when startDrag resolves (finally block) or on drop.
        promiseDrops.endDrag()
        externalDragHasLargeImage = false
        currentDragSourcePaths = []
        lastDragPosition = null
        // lastPushedSelfDragOp resets on the next enter. Do NOT clear the fingerprint
        // here; that's the key to re-entry detection
      }
    })
  }

  /** Unsubscribes the three listeners and stops modifier tracking. Called from `onDestroy`. */
  function cleanup(): void {
    unlistenDragImageSize?.()
    unlistenDragModifiers?.()
    unlistenDragDrop?.()
    promiseDrops.cleanup()
    stopDragAutoScroll()
    stopModifierTracking()
  }

  return {
    init,
    cleanup,
    /** Live getter for the active drop-target pane (drives the `drop-target-active` class). */
    getDropTargetPane: () => dropTargetPane,
    // Handlers exposed for characterization tests.
    handleFileDrop,
    extractFolderName,
    buildOverlayFileInfos,
    resolveTargetDisplayName,
    handleDragEnter,
    targetPathOf,
    handleDragOver,
    runDragAutoScrollFrame,
    stopDragAutoScroll,
    pushSelfDragOpIfChanged,
    handleDrop,
    clearDropTargets,
  }
}
