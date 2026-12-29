/**
 * Reactive scan-preview orchestration lifted out of `TransferDialog.svelte`.
 *
 * Owns the deep recursive scan preview that feeds the dialog's Size bar and
 * file/dir tallies: the live counters, the four scan-progress Tauri listeners,
 * the `startScan()` / `cancelPreview()` lifecycle, and the Copy/Move toggle
 * `$effect` that (re)starts or cancels the preview when the user flips to or
 * away from a same-volume move.
 *
 * The factory takes its reactive inputs (source paths, source volume
 * id, the `isSameVolumeMove` gate, and the dialog's `confirmed` / `destroyed`
 * flags) via getter callbacks, matching the codebase's established factory
 * pattern (`createTypeToJumpState`, `createDragDropController`). State is exposed
 * through getters; the dialog reads them in its markup and derivations.
 *
 * ## Why the same-volume gating lives here
 *
 * A same-volume move is a server-side rename (zero bytes), so the deep byte scan
 * is pure waste — on a NAS it used to cost 30–40 s of "Verifying before move…".
 * `start()` runs the initial scan only when NOT a same-volume move; the toggle
 * `$effect` handles LATER flips. The `$effect` is created synchronously in the
 * factory body (the `initListingDiffSync` pattern, landmine L3) so it lands in
 * the component's effect-tracking context — it must NOT move into `start()`.
 *
 * What makes a move a rename (one non-default volume, or the local disk's
 * `localMoveIsRename` answer) is the dialog's `isSameVolumeMove`, not this
 * factory's; the factory only reacts to the boolean.
 */

import { untrack } from 'svelte'
import {
  startScanPreview,
  cancelScanPreview,
  onScanPreviewProgress,
  onScanPreviewComplete,
  onScanPreviewError,
  onScanPreviewCancelled,
  type UnlistenFn,
  type CompressedSizeEstimate,
  type ScanPreviewPurpose,
  type ScanPreviewRefusal,
  type NameFilter,
  type OsJunkFiles,
} from '#lib/tauri-commands/index.js'
import type { NamePortabilityTally } from '#lib/ipc/bindings.js'
import { getSetting } from '#lib/settings/index.js'
import { sameNameFilter } from '#lib/utils/name-filter.js'
import { ScanThroughput } from '../scan-throughput'

export interface TransferScanStateDeps {
  /** Source paths to scan (static prop). */
  getSourcePaths: () => string[]
  /** Real source volume id, forwarded so the scan stats the right volume. */
  getSourceVolumeId: () => string
  /**
   * Whether the active operation is a move that renames in place (zero bytes).
   * Reactive: read inside the toggle `$effect` so a Copy/Move flip, a new
   * destination, or the rename probe's answer (re)starts or cancels the preview.
   */
  getIsSameVolumeMove: () => boolean
  /** Whether the user has confirmed (so the toggle effect doesn't restart a scan mid-confirm). */
  getConfirmed: () => boolean
  /** Whether the dialog is being destroyed (so the toggle effect doesn't restart a scan on teardown). */
  getDestroyed: () => boolean
  /**
   * Which dialog the scan serves, read at scan start. A transfer's walk builds the
   * operation's live tree; a compress's samples a compressed-size estimate, which
   * rides the scan-complete event and is absent for remote sources (never sampled).
   */
  getScanPurpose: () => ScanPreviewPurpose
  /**
   * What the transfer will leave out (#314), read at scan start so the walk leaves the same
   * files out and the tallies match what the operation writes. Reactive: a flip restarts the
   * preview (the OS-junk `$effect` below).
   */
  getOsJunkFiles: () => OsJunkFiles
  /**
   * The copy's "Only some files" once its typing rests, `null` when it takes everything. Read at
   * scan start like the junk choice; reactive, and only a filter with other patterns restarts.
   */
  getOnlyFiles: () => NameFilter | null
}

export function createTransferScanState(deps: TransferScanStateDeps) {
  // Scan preview state
  let previewId = $state<string | null>(null)
  let filesFound = $state(0)
  let dirsFound = $state(0)
  // `bytesFound` is the write footprint (what the copy writes). `dedupBytesFound`
  // is the `du`-equivalent source size; the two differ only when the source has
  // hardlinks (cargo `target/`, Time Machine, deduped backups), in which case the
  // dialog shows a one-line note clarifying the gap.
  let bytesFound = $state(0)
  let dedupBytesFound = $state(0)
  // Files whose length shows only at their end (a single `.gz`), which `bytesFound`
  // counts as nothing: the dialog shows the size as a floor then (`unknownLengthFiles`).
  let unknownLengthFiles = $state(0)
  // Compressed-size estimate (Compress mode, local sources only). `null` while
  // scanning, for remote sources, and for copy/move. Carries the per-class
  // level-6 subtotals so the dialog re-scales to the chosen level with no
  // re-scan. Set from the complete event (and the recovery path).
  let estimatedBytes = $state<CompressedSizeEstimate | null>(null)
  // The names Windows can't use as they are, counted by a transfer's walk (`name_tally.rs`),
  // destination-blind: the dialog asks the destination which classes it warns about. `null`
  // while scanning and for a compress's or delete's walk.
  let namePortability = $state<NamePortabilityTally | null>(null)
  // The honest-progress extras (`../scan-progress.ts`): the walk's rate while it
  // counts, and the index's file total when it covers every source.
  let filesPerSecond = $state<number | null>(null)
  let bytesPerSecond = $state<number | null>(null)
  let expectedFilesTotal = $state<number | null>(null)
  const throughput = new ScanThroughput()
  // How many files "Only some files" leaves out, known once the walk is done.
  let leftOutByFilter = $state(0)
  /** The filter of the current preview (the last one started): what its counts are true for. */
  let walkedOnlyFiles = $state.raw<NameFilter | null>(null)
  let isScanning = $state(false)
  let scanComplete = $state(false)
  // Why the scan stopped without an answer, or `null` while all is well. A scan
  // that ends this way used to just drop its spinner and leave the tallies at
  // zero, which reads as "this folder is empty" rather than "I couldn't look".
  // `timedOut` is the backend watchdog's typed flag (the volume counted nothing
  // for a minute); it's the one case worth naming to the user, and the one
  // where retrying is a sensible thing to offer.
  let scanFailure = $state<{ timedOut: boolean } | null>(null)
  // Why the preview wouldn't even start, or `null`. Unlike `scanFailure` this
  // is no partial count and no retry: no volume answers for the source (a phone
  // unplugged under a search-results pane), so walking again can't help, and
  // the dialog refuses to confirm.
  let sourceRefusal = $state<ScanPreviewRefusal | null>(null)
  let unlisteners: UnlistenFn[] = []

  // Promise that resolves once the startScanPreview IPC has returned, so the backend has
  // registered the preview before an operation names it. handleConfirm awaits this; a
  // confirm that dispatched sooner would find no preview to claim and re-walk the tree
  // beside the one already running. Kept outside $state: it's a handle the confirm path
  // awaits, not a rendered value.
  let scanStarted: Promise<void> = Promise.resolve()
  /** Whether `start()` ran: until then nothing else starts a scan, or the dialog's mount would start a second. */
  let started = false

  /** Cleans up event listeners for scan preview. */
  function cleanup() {
    for (const unlisten of unlisteners) {
      unlisten()
    }
    unlisteners = []
  }

  /** Accepts the event if it belongs to our scan, filtering stale events from previous scans. */
  function isOurScanEvent(eventPreviewId: string): boolean {
    return previewId !== null && eventPreviewId === previewId
  }

  /** Bumped by every start and by `cancelPreview()`, so a start can tell it was overtaken. */
  let startGeneration = 0

  /**
   * Starts the scan preview to count files/dirs/bytes.
   *
   * Something can overtake it while the listeners are still registering: the dialog closing (an
   * MCP `dialog_confirm` or a quick Escape), or the toggle to a same-volume move, whose
   * `cancelPreview()` resets the scan state and may be followed by a fresh start on the toggle
   * back. So it reads its inputs BEFORE the first await, because the getters read the dialog's
   * props, both parents (`DialogManager`, `DialogGallery`) null their props object on close, and
   * a prop read after that throws. Past each await, an overtaken start keeps nothing: late
   * listeners go straight back, no scan starts, and a preview whose id lands late is freed here,
   * since a cancel can cross the start on its way to the backend.
   *
   * The id is minted HERE, before the IPC, and set as `previewId` at once: the listeners match
   * the walk's events from the first one (no "events before the id came back" window), and a
   * Cancel can free the preview by id while the start is still on its way. The backend reads a
   * cancel that beat its start as "walk nothing" (`ScanPreviews::register_preview`).
   */
  async function startScan() {
    const generation = ++startGeneration
    const isOvertaken = (): boolean => deps.getDestroyed() || generation !== startGeneration
    /** Keeps a scan listener for `cleanup`, or hands it straight back once this start is overtaken. */
    const keepListener = (unlisten: UnlistenFn): void => {
      if (isOvertaken()) unlisten()
      else unlisteners.push(unlisten)
    }
    const sourcePaths = deps.getSourcePaths()
    const sourceVolumeId = deps.getSourceVolumeId()
    const purpose = deps.getScanPurpose()
    const osJunkFiles = deps.getOsJunkFiles()
    const onlyFiles = deps.getOnlyFiles()
    walkedOnlyFiles = onlyFiles
    // Subscribe to events BEFORE starting scan (avoid missing fast completions)
    keepListener(
      await onScanPreviewProgress((event) => {
        if (!isOurScanEvent(event.previewId)) return
        filesFound = event.filesFound
        dirsFound = event.dirsFound
        bytesFound = event.bytesFound
        expectedFilesTotal = event.expectedFilesTotal ?? null
        const rates = throughput.push({ timestampMs: Date.now(), files: event.filesFound, bytes: event.bytesFound })
        filesPerSecond = rates.filesPerSecond
        bytesPerSecond = rates.bytesPerSecond
      }),
    )
    keepListener(
      await onScanPreviewComplete((event) => {
        if (!isOurScanEvent(event.previewId)) return
        filesFound = event.filesTotal
        dirsFound = event.dirsTotal
        bytesFound = event.bytesTotal
        dedupBytesFound = event.dedupBytesTotal
        unknownLengthFiles = event.unknownLengthFiles ?? 0
        estimatedBytes = event.estimatedCompressedBytes ?? null
        namePortability = event.namePortability ?? null
        leftOutByFilter = event.leftOutByFilter ?? 0
        isScanning = false
        scanComplete = true
        clearRates()
      }),
    )
    keepListener(
      await onScanPreviewError((event) => {
        if (!isOurScanEvent(event.previewId)) return
        isScanning = false
        clearRates()
        // Keep whatever stats we have, and record WHY they stopped: the dialog
        // owes the user the difference between "that's all of it" and "I lost
        // the volume partway through".
        scanFailure = { timedOut: event.timedOut ?? false }
      }),
    )
    keepListener(
      await onScanPreviewCancelled((event) => {
        if (!isOurScanEvent(event.previewId)) return
        isScanning = false
        clearRates()
      }),
    )

    if (isOvertaken()) return

    // Start the scan
    isScanning = true
    clearRates()
    expectedFilesTotal = null
    scanFailure = null
    sourceRefusal = null
    const mintedId = crypto.randomUUID()
    previewId = mintedId
    const progressIntervalMs = getSetting('fileOperations.progressUpdateInterval')
    const result = await startScanPreview(
      mintedId,
      sourcePaths,
      purpose,
      progressIntervalMs,
      sourceVolumeId,
      osJunkFiles,
      onlyFiles,
    )
    if ('refusal' in result) {
      // Nothing started, so there's nothing to free and no event to wait for.
      if (!isOvertaken()) {
        previewId = null
        isScanning = false
        sourceRefusal = result.refusal
      }
      return
    }
    if (isOvertaken()) {
      // Whatever overtook this start freed the id already, but that cancel may have reached the
      // backend first and left a tombstone; this second free drops it. The backend leaves a
      // preview an operation already claimed alone, so this frees only an orphan.
      void cancelScanPreview(mintedId)
    }
  }

  /** Cancels the in-flight deep scan preview and resets its state, without
   *  touching the (independent) conflict check. Used when the user flips to a
   *  same-volume Move, where the deep byte scan is waste — the move is a
   *  rename. Idempotent: a no-op when no preview is running. */
  function cancelPreview() {
    startGeneration++ // a start still in flight drops its result and frees its own late preview
    if (previewId) {
      void cancelScanPreview(previewId)
    }
    cleanup() // drop the scan-preview listeners
    previewId = null
    isScanning = false
    scanComplete = false
    filesFound = 0
    dirsFound = 0
    bytesFound = 0
    dedupBytesFound = 0
    unknownLengthFiles = 0
    estimatedBytes = null
    namePortability = null
    leftOutByFilter = 0
    clearRates()
    expectedFilesTotal = null
    scanFailure = null
    sourceRefusal = null
    scanStarted = Promise.resolve()
  }

  /** A walk that isn't moving has no rate, and the next one starts from fresh samples. */
  function clearRates() {
    throughput.reset()
    filesPerSecond = null
    bytesPerSecond = null
  }

  /** Walks the source again after a scan that couldn't finish. The old preview
   *  is freed first (the backend settled it, but its entry is ours to release),
   *  and the listeners are rebuilt with it, so the retry can't adopt the dead
   *  scan's events. */
  function retry() {
    cancelPreview()
    scanStarted = startScan()
  }

  /** Starts the initial scan unless this is a same-volume move (server-side
   *  rename, zero bytes — the deep recursive byte scan is pure waste). Called
   *  from the dialog's `onMount`. Tracks the promise via `scanStarted` so the
   *  confirm path can await it (ensures `previewId` is set before `onConfirm`). */
  function start() {
    started = true
    if (!deps.getIsSameVolumeMove()) {
      scanStarted = startScan()
    }
  }

  /** Frees the scan preview (cancels an in-flight scan and evicts any cached
   *  `CachedScanResult`) and drops the listeners. Called on plain cancel/dismiss.
   *  Regardless of `isScanning`, so a dismiss after the scan completed doesn't
   *  leak the cache. When the user CONFIRMED, the caller uses `cleanup()` instead
   *  so the progress dialog can consume the still-needed preview. */
  function freeAndCleanup() {
    if (previewId) {
      void cancelScanPreview(previewId)
    }
    cleanup()
  }

  // Copy/Move toggle gating for same-volume moves. `startScan()` runs once via
  // `start()` for the initial operation; this effect handles LATER toggles:
  //  - flip to a same-volume Move → cancel the deep recursive preview (a
  //    rename moves zero bytes, so there's nothing for the Size bar to show).
  //  - flip away (to Copy, or to a cross-volume Move) → (re)start the preview,
  //    because Copy genuinely needs byte totals for its Size bar.
  // The conflict check is independent, so it's unaffected. Created synchronously
  // in the factory body (L3) so it lands in the component's effect-tracking
  // context — NOT inside start()/onMount.
  let toggleEffectInitialized = false
  $effect(() => {
    // Track the reactive inputs.
    const sameVolumeMove = deps.getIsSameVolumeMove()
    if (!toggleEffectInitialized) {
      // Skip the first run: `start()` owns the initial scan/skip decision.
      toggleEffectInitialized = true
      return
    }
    // A switch before the first start (a key remembered from before the dialog opened): `start()`
    // reads the operation it ends on.
    if (!started) return
    if (sameVolumeMove) {
      cancelPreview()
    } else if (!previewId && !deps.getConfirmed() && !deps.getDestroyed()) {
      // No preview running and we're back on a path that needs one: start it.
      scanStarted = startScan()
    }
  })

  // The "skip system clutter files" toggle: the walk leaves out what the transfer will, so a
  // flip walks again with the new choice (the old preview is freed, its tallies reset). Like
  // the toggle effect above, created in the factory body (L3) and skipping its first run,
  // which `start()` owns. A same-volume move has no preview to redo.
  let osJunkEffectInitialized = false
  $effect(() => {
    deps.getOsJunkFiles()
    if (!osJunkEffectInitialized) {
      osJunkEffectInitialized = true
      return
    }
    // Untracked: only the toggle reruns this. The same-volume flip is the effect above's.
    untrack(() => {
      if (deps.getConfirmed() || deps.getDestroyed() || deps.getIsSameVolumeMove()) return
      cancelPreview()
      scanStarted = startScan()
    })
  })

  /**
   * Walks again when the copy's filter isn't the one the preview walked with, so its counts, and the
   * preview a confirm hands over, always belong to the filter. A confirm calls it itself, before it
   * reads `scanStarted`: the effect below would run too late for it.
   */
  function followOnlyFiles(): void {
    if (!started || sameNameFilter(walkedOnlyFiles ?? undefined, deps.getOnlyFiles() ?? undefined)) return
    if (deps.getConfirmed() || deps.getDestroyed() || deps.getIsSameVolumeMove()) return
    cancelPreview()
    scanStarted = startScan()
  }

  // Last, so a mode switch that both effects above and this one see restarts the walk once.
  $effect(() => {
    deps.getOnlyFiles()
    untrack(followOnlyFiles)
  })

  return {
    start,
    retry,
    followOnlyFiles,
    cancelPreview,
    freeAndCleanup,
    /** Drops the scan-preview listeners WITHOUT cancelling the preview. Used on
     *  destroy after the user confirmed: the progress dialog consumes the scan. */
    cleanup,
    /** Awaitable handle: resolves once the `startScanPreview` IPC has returned (the backend holds the preview). */
    get scanStarted() {
      return scanStarted
    },
    get previewId() {
      return previewId
    },
    get filesFound() {
      return filesFound
    },
    get dirsFound() {
      return dirsFound
    },
    /** `ScanThroughput`'s rate while the walk counts, else `null`. */
    get filesPerSecond() {
      return filesPerSecond
    },
    get bytesPerSecond() {
      return bytesPerSecond
    },
    /** The index's file total for these sources, or `null` when it doesn't cover them all. */
    get expectedFilesTotal() {
      return expectedFilesTotal
    },
    get bytesFound() {
      return bytesFound
    },
    get dedupBytesFound() {
      return dedupBytesFound
    },
    get unknownLengthFiles() {
      return unknownLengthFiles
    },
    /** Compressed-size estimate (Compress + local only), or `null`. */
    get estimatedBytes() {
      return estimatedBytes
    },
    /** The walk's names Windows can't use as they are, or `null`. */
    get namePortability() {
      return namePortability
    },
    /** How many files the filter leaves out: `0` until the walk is done, and without a filter. */
    get leftOutByFilter() {
      return leftOutByFilter
    },
    /** The filter these counts are for, `null` for every file. */
    get walkedOnlyFiles() {
      return walkedOnlyFiles
    },
    get isScanning() {
      return isScanning
    },
    /** Why the scan stopped without an answer, or `null`. */
    get scanFailure() {
      return scanFailure
    },
    /** Why the preview refused to start (the source isn't connected), or `null`. */
    get sourceRefusal() {
      return sourceRefusal
    },
    get scanComplete() {
      return scanComplete
    },
  }
}
