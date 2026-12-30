/** The operation behind the stop dialog: who it was and where it ran, for its numbers and "Copy the rest". */

import type { TransferProgressPropsData } from '#lib/file-explorer/pane/dialogs/dialog-props.js'
import type { NotTransferred, TransferTally } from '#lib/ipc/bindings.js'
import { getVolumes } from '#lib/stores/volume-store.svelte.js'
import { getMainWindowOperationRows } from '../queue/main-window-operations.svelte'
import { folderNames } from '../queue/row-items'
import { deriveTransferLabel } from '../transfer/transfer-dialog-utils'

export interface StoppedOperation {
  operationId: string
  sourcePath: string | null
  destinationPath: string | null
  sourceName: string
  destinationName: string
}

function rowOf(operationId: string) {
  return getMainWindowOperationRows().find(({ snapshot }) => snapshot.operationId === operationId)?.snapshot
}

/** `birth` is what this window started it with; one it only watched is read off its queue row. */
export function stoppedOperation(
  operationId: string | null,
  birth: TransferProgressPropsData | null,
): StoppedOperation | null {
  if (operationId === null) return null
  const row = rowOf(operationId)
  const sourcePath = birth?.sourceFolderPath ?? row?.source ?? null
  const destinationPath = birth?.destinationPath ?? row?.destination ?? null
  const known = birth === null && row !== undefined ? folderNames(row) : undefined
  const name = (path: string | null, volumeId: string | undefined): string => {
    const volume = getVolumes().find((candidate) => candidate.id === volumeId)
    return path === null ? '' : deriveTransferLabel(path, volume?.path ?? '/', volume?.name ?? '')
  }
  return {
    operationId,
    sourcePath,
    destinationPath,
    sourceName: known?.source ?? name(sourcePath, birth?.sourceVolumeId),
    destinationName: known?.destination ?? name(destinationPath, birth?.destVolumeId),
  }
}

/** What the stopped operation left behind, off its kept row, which lands a moment after the stop: without the items. */
export function keptList(operationId: string | null): NotTransferred | null {
  return operationId === null ? null : (rowOf(operationId)?.notTransferred ?? null)
}

/** The stopped operation's numbers off its kept row, for a view that heard no `write-error` of its own. */
export function keptTally(operationId: string | null): TransferTally | null {
  return keptList(operationId)?.tally ?? null
}

/** Whether the queue kept the stopped operation's row and says it can't start again. */
export function keptWithoutRetry(operationId: string | null): boolean {
  if (operationId === null) return true
  const row = rowOf(operationId)
  return row?.status === 'failed' && !row.canRetry
}
