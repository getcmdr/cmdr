import type { TransferCompletePayload } from '#lib/file-explorer/pane/dialogs/dialog-props.js'
import type { WriteCompleteEvent } from '#lib/ipc/bindings.js'

/** What a finished operation tells the window that shows or watches it, nulls where the wire
 *  leaves a field out. */
// eslint-disable-next-line complexity -- one default per field the wire may leave out, and no decision among them
export function completionPayload(event: WriteCompleteEvent): TransferCompletePayload {
  // What couldn't go is among the skipped, and the summary says it: here it would read as "already existed".
  const left = event.notTransferred?.files ?? 0
  return {
    filesProcessed: event.filesProcessed - left,
    filesSkipped: event.filesSkipped - left,
    ...(left > 0 ? { leftBehind: left } : {}),
    bytesProcessed: event.bytesProcessed,
    appearedDuringMove: event.appearedDuringMove ?? null,
    topLevelSkipped: event.topLevelSkipped ?? null,
    refused: event.refused ?? null,
    mayBeDeleted: event.mayBeDeleted ?? null,
    metadataLeftBehind: event.metadataLeftBehind ?? null,
    lockedKept: event.lockedKept ?? null,
    durabilityUnconfirmed: event.durabilityUnconfirmed ?? null,
    alreadyGone: event.alreadyGone ?? null,
    attributeSkips: event.attributeSkips ?? null,
    leftOut: event.leftOut ?? null,
    skipReasons: event.skipReasons ?? [],
    outOfReach: event.outOfReach ?? null,
    askedAboutArchive: event.askedAboutArchive ?? null,
    keptAside: event.keptAside ?? [],
    unlistedInArchive: event.unlistedInArchive ?? 0,
    sourceUnchecked: event.sourceUnchecked ?? false,
    foldersRemoved: event.foldersRemoved ?? 0,
    nothingLeft: event.nothingLeft ?? false,
    leftOutByFilter: event.leftOutByFilter ?? 0,
  }
}
