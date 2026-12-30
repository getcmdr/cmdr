// Drive-indexing event listeners: typed wrappers over the generated `events.*`
// helpers. Each payload is the `tauri-specta` event type, checked at compile
// time against the matching Rust struct. Call the returned `UnlistenFn` in
// `onDestroy` (or app teardown) to avoid leaks.

import { commands, events, type IndexFreshnessChangedEvent } from '#lib/ipc/bindings.js'
import { forwardIpc, listenEvent } from './ipc-types'

/** Fires when a full scan starts, carrying the per-scan calibration. */
export const onIndexScanStarted = listenEvent(() => events.indexScanStarted)

/** Fires every ~500 ms during a full scan with the live entry/dir/byte counters. */
export const onIndexScanProgress = listenEvent(() => events.indexScanProgress)

/** Fires when a full scan completes, carrying the final totals. */
export const onIndexScanComplete = listenEvent(() => events.indexScanComplete)

/**
 * Fires when a network (SMB/MTP) scan ends WITHOUT completing (disconnected,
 * canceled, timed out). Carries no completion facts — it just tells the FE to
 * clear the volume's live activity so an aborted scan leaves no stuck row.
 */
export const onIndexScanAborted = listenEvent(() => events.indexScanAborted)

/**
 * Fires when a branch of a drive goes under the walker, and the folder sizes
 * inside it (and above it) can move until it's done. Already debounced by one
 * second in the backend: a walk that finishes inside a second never sends one, so
 * the frontend renders exactly what it's told and holds no timers of its own.
 */
export const onIndexCoverageBranchStarted = listenEvent(() => events.indexCoverageBranchStarted)

/**
 * Fires when a drive's first index moves on to its next phase, carrying the label
 * for what it is covering now (their own folders, then the rest of home, then the
 * rest of the drive). The backend classifies it; the frontend renders the label
 * it is handed.
 */
export const onIndexCoveragePhaseStarted = listenEvent(() => events.indexCoveragePhaseStarted)

/** Fires when a branch stops being walked, on every exit path. Never held back,
 *  so a row can't keep an hourglass for a walk that stopped. */
export const onIndexCoverageBranchEnded = listenEvent(() => events.indexCoverageBranchEnded)

/**
 * Fires when a volume's top-level indexing phase changes (a transition in the
 * `Scanning → Aggregating → Reconciling → Live` pipeline, plus `Replaying` and
 * `Idle`). Per-volume, unlike the global debug-window phase timeline. Drives the
 * per-volume step checklist: the FE maps the typed `phase` to a step.
 */
export const onIndexPhaseChanged = listenEvent(() => events.indexPhaseChanged)

/** Fires during aggregation with the current phase and progress. */
export const onIndexAggregationProgress = listenEvent(() => events.indexAggregationProgress)

/** Fires when aggregation finishes, carrying the volume whose pass completed. */
export const onIndexAggregationComplete = listenEvent(() => events.indexAggregationComplete)

/**
 * Fires when a drive's index has been marked for a rebuild because the drive went
 * away while Cmdr was writing to it. Once per marker write, never per launch, and
 * nothing is asked of the person: the rebuild is already arranged.
 */
export const onIndexNeedsFreshScan = listenEvent(() => events.indexNeedsFreshScan)

/** Fires when a full rescan is triggered, carrying the reason for a user toast. */
export const onIndexRescanNotification = listenEvent(() => events.indexRescanNotification)

/** Fires every ~500 ms during FSEvents-journal replay with the live counters. */
export const onIndexReplayProgress = listenEvent(() => events.indexReplayProgress)

/** Fires when replay completes. */
export const onIndexReplayComplete = listenEvent(() => events.indexReplayComplete)

/**
 * Fires when an open listing's folder sizes moved in the index. The backend sends it only for the
 * listings an update touched (`src-tauri/src/listing_index_sizes/`).
 */
export const onListingIndexSizesChanged = listenEvent(() => events.listingIndexSizesChanged)

/** Fires when the memory watchdog stops indexing to avoid a system crash. */
export const onIndexMemoryWarning = listenEvent(() => events.indexMemoryWarning)

/**
 * Fires when a volume's index freshness changes to a NEW value (the badge
 * refreshes; the one-time stale dialog fires on the exact Fresh→Stale edge).
 */
export const onIndexFreshnessChanged = listenEvent(() => events.indexFreshnessChanged)

/**
 * Replays a freshness event the backend normally owns. DEV-ONLY: the dialog
 * gallery's `drive-index-stale` row uses it to open that dialog through its real
 * trigger path (`StaleDriveDialog` self-mounts off this event and takes no
 * props), and nothing in the product emits index events from the frontend.
 *
 * It changes no backend state, so the freshness badge stays on the volume's
 * REAL freshness: `drive-index-manager` reacts by refetching the true status.
 */
export function emitIndexFreshnessChanged(payload: IndexFreshnessChangedEvent): Promise<void> {
  return events.indexFreshnessChanged.emit(payload)
}

// ============================================================================
// Drive-indexing commands
// ============================================================================
// Callers branch on the typed `Result`/error discriminant, so these are passthroughs.

/** Reads the global drive-indexing status (running/idle, per-volume summary). */
export const getIndexStatus = forwardIpc(() => commands.getIndexStatus)

/** Per-volume index status keyed by volume id (the per-drive badge surface). */
export const getVolumeIndexStatusById = forwardIpc(() => commands.getVolumeIndexStatusById)

/** Turns on indexing for a specific drive. */
export const enableDriveIndex = forwardIpc(() => commands.enableDriveIndex)

/** Turns off indexing for a specific drive, preserving its DB on disk. */
export const disableDriveIndex = forwardIpc(() => commands.disableDriveIndex)

/** Forgets a drive's index entirely: stops it and deletes its index DB. */
export const forgetDriveIndex = forwardIpc(() => commands.forgetDriveIndex)

/** Forces a fresh full rescan of a drive (the menu's "Rescan now"). */
export const rescanDriveIndex = forwardIpc(() => commands.rescanDriveIndex)

/** Clears EVERY drive's index, including databases no drive is indexing right now. */
export const clearDriveIndex = forwardIpc(() => commands.clearDriveIndex)

/**
 * How many bytes every drive's index takes up on disk. Reads the files, so it
 * answers on a machine with drive indexing off — where a search's walk is the
 * only thing that ever wrote an index. `0` means there's nothing to clear.
 */
export const getIndexDiskUsage = forwardIpc(() => commands.getIndexDiskUsage)

/**
 * Records that the person opened a folder, for "Go to folder" and folder importance. The backend
 * decides whether the drive counts (`src-tauri/src/visits_host/which_folders.rs`) and never asks it
 * anything. Fire-and-forget: it never throws and never blocks navigation. Call it without awaiting.
 */
export function recordVisit(volumeId: string, path: string) {
  return commands.recordVisit({ volumeId, path })
}
