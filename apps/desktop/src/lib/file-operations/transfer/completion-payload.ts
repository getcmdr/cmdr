import type { WriteCompleteEvent } from '#lib/ipc/bindings.js'
import type { TransferCompletePayload } from '#lib/file-explorer/pane/dialogs/dialog-props.js'

/** What the parent hears about a completion, nulls where the wire leaves a field out. */
export function completionPayload(event: WriteCompleteEvent): TransferCompletePayload {
  return {
    filesProcessed: event.filesProcessed,
    filesSkipped: event.filesSkipped,
    bytesProcessed: event.bytesProcessed,
    appearedDuringMove: event.appearedDuringMove ?? null,
    topLevelSkipped: event.topLevelSkipped ?? null,
    refused: event.refused ?? null,
    metadataLeftBehind: event.metadataLeftBehind ?? null,
    lockedKept: event.lockedKept ?? null,
    durabilityUnconfirmed: event.durabilityUnconfirmed ?? null,
    alreadyGone: event.alreadyGone ?? null,
    attributeSkips: event.attributeSkips ?? null,
    leftOut: event.leftOut ?? null,
    skipReasons: event.skipReasons ?? [],
    outOfReach: event.outOfReach ?? null,
    unlistedInArchive: event.unlistedInArchive ?? 0,
  }
}
