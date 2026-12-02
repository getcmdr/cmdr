// Drive-indexing event listeners and commands.

import { commands, events, type IndexFreshnessChangedEvent } from '#lib/ipc/bindings.js'
import { forwardIpc, listenEvent } from './ipc-types'

export const onIndexScanStarted = listenEvent(() => events.indexScanStarted)

export const onIndexScanProgress = listenEvent(() => events.indexScanProgress)

export const onIndexScanComplete = listenEvent(() => events.indexScanComplete)

export const onIndexScanAborted = listenEvent(() => events.indexScanAborted)

export const onIndexCoverageBranchStarted = listenEvent(() => events.indexCoverageBranchStarted)

export const onIndexCoveragePhaseStarted = listenEvent(() => events.indexCoveragePhaseStarted)

export const onIndexCoverageBranchEnded = listenEvent(() => events.indexCoverageBranchEnded)

export const onIndexPhaseChanged = listenEvent(() => events.indexPhaseChanged)

export const onIndexAggregationProgress = listenEvent(() => events.indexAggregationProgress)

export const onIndexAggregationComplete = listenEvent(() => events.indexAggregationComplete)

export const onIndexNeedsFreshScan = listenEvent(() => events.indexNeedsFreshScan)

export const onIndexRescanNotification = listenEvent(() => events.indexRescanNotification)

export const onIndexReplayProgress = listenEvent(() => events.indexReplayProgress)

export const onIndexReplayComplete = listenEvent(() => events.indexReplayComplete)

export const onListingIndexSizesChanged = listenEvent(() => events.listingIndexSizesChanged)

export const onIndexMemoryWarning = listenEvent(() => events.indexMemoryWarning)

export const onIndexFreshnessChanged = listenEvent(() => events.indexFreshnessChanged)

/**
 * Replays a freshness event the backend normally owns (DEV-ONLY: dialog gallery's `drive-index-stale`).
 */
export function emitIndexFreshnessChanged(payload: IndexFreshnessChangedEvent): Promise<void> {
  return events.indexFreshnessChanged.emit(payload)
}

// ============================================================================
// Drive-indexing commands
// ============================================================================
// Callers branch on the typed `Result`/error discriminant, so these are passthroughs.

export const getIndexStatus = forwardIpc(() => commands.getIndexStatus)

export const getVolumeIndexStatusById = forwardIpc(() => commands.getVolumeIndexStatusById)

export const enableDriveIndex = forwardIpc(() => commands.enableDriveIndex)

export const disableDriveIndex = forwardIpc(() => commands.disableDriveIndex)

export const forgetDriveIndex = forwardIpc(() => commands.forgetDriveIndex)

export const rescanDriveIndex = forwardIpc(() => commands.rescanDriveIndex)

export const clearDriveIndex = forwardIpc(() => commands.clearDriveIndex)

export const getIndexDiskUsage = forwardIpc(() => commands.getIndexDiskUsage)

/** Fire-and-forget folder-visit signal (call without awaiting). */
export function recordVisit(volumeId: string, path: string) {
  return commands.recordVisit({ volumeId, path })
}
