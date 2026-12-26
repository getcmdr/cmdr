/**
 * The starts behind one confirm in the dialog's Extract mode: each archive is an operation of its
 * own, so each can fail, ask for its password, or be canceled without the others.
 *
 * One archive goes the way of any F5 (`startsFor`'s one is started like a copy). Several start
 * here, in the picked order, each awaited before the next so the queue holds them in that order, and
 * straight in the background: no progress dialog, ONE toast for the lot, and one more naming the ones
 * that were refused. From there every operation is watched like any background job
 * (`background-operations.svelte.ts`), so a password stop or an ending reaches the person the same way.
 *
 * ❗ An MCP `dialog_confirm` waits for ONE operation id. It gets the first archive's that started, and
 * hears a refusal only when none did; the rest are in the queue it reads.
 */

import { tString } from '#lib/intl/messages.svelte.js'
import { formatInteger } from '#lib/intl/number-format.js'
import { getAppLogger } from '#lib/logging/logger.js'
import { showQueueBatchHandoffToast } from '#lib/file-operations/queue/queue-handoff-toast.js'
import type { ExtractChoice } from '#lib/file-operations/transfer/extract-types.js'
import {
  answerOperationRefused,
  answerOperationStarted,
  startTransferOperation,
} from '#lib/file-operations/transfer/transfer-dispatch.js'
import { itemsDone } from '#lib/file-operations/transfer/transfer-complete-toast.js'
import { getUserFriendlyMessage } from '#lib/file-operations/transfer/transfer-error-messages.js'
import { shownName } from '#lib/path/escape.js'
import { lastName } from '#lib/path/grammar.js'
import { addToast } from '#lib/ui/toast/index.js'
import { plainText } from '#lib/utils/plain-text.js'
import type { WriteOperationError } from '../../types'
import type { TransferCompletePayload, TransferProgressPropsData } from '../dialogs/dialog-props'
import { createTransferPaneEffects, type TransferPaneEffectsDeps } from './transfer-pane-effects'

const log = getAppLogger('fileExplorer')

/** How many refused archives the toast names before it counts the rest. */
const NAMED_REFUSALS = 5

/**
 * The operations one confirm starts: `confirmed` itself, or, extracting, one copy per archive. Each
 * names its own archive as its one source and carries what every re-dispatch needs (`extract`). The
 * dialog's counts are of everything picked, so none of them takes those along.
 *
 * Several run in the background, whichever button was pressed; one does only when it was that one.
 */
export function startsFor(
  props: TransferProgressPropsData,
  extract: ExtractChoice | undefined,
  startInBackground: boolean | undefined,
): TransferProgressPropsData[] {
  const confirmed =
    startInBackground || (extract?.archivePaths.length ?? 0) > 1 ? { ...props, startInBackground: true } : props
  if (!extract) return [confirmed]
  return extract.archivePaths.map((archivePath) => ({
    ...confirmed,
    operationType: 'copy',
    sourcePaths: [archivePath],
    extract: { archivePath, landing: extract.landing },
    previewId: null,
    preKnownConflicts: [],
    destinationName: undefined,
    fileCount: undefined,
    folderCount: undefined,
    // Extracting beside the archive looks like a duplicate of it, and there's no copy to name.
    duplicateFollowUp: 'nothing',
  }))
}

/** Whether an extract ended with nothing to show for it. In the background nobody would hear of it, so
 *  this speaks, unless a notice already said that the archive had gone. */
export function extractLandedNothing(props: TransferProgressPropsData, payload: TransferCompletePayload): boolean {
  return props.extract !== undefined && itemsDone(payload) === 0 && !payload.nothingLeft
}

/** The archive an extract unpacks, as a person reads its name. `undefined` for any other operation. */
export function extractedArchiveName(props: TransferProgressPropsData | null): string | undefined {
  return props?.extract && shownName(lastName(props.extract.archivePath))
}

interface RefusedStart {
  props: TransferProgressPropsData
  error: WriteOperationError
}

export interface ExtractStartsDeps extends TransferPaneEffectsDeps {
  /** Hands a started operation to the background watch. */
  watch: (props: TransferProgressPropsData, operationId: string) => void
  /** A start refused for want of the archive's password: a question, so its owner asks it, and the
   *  toast doesn't name it. */
  onStartRefused: (props: TransferProgressPropsData, error: WriteOperationError) => void
}

/** Starts several archives, one after the other, and says once how that went. */
export async function startExtracts(starts: TransferProgressPropsData[], deps: ExtractStartsDeps): Promise<void> {
  const mcpRequestId = starts[0]?.mcpRequestId
  const refused: RefusedStart[] = []
  let firstOperationId: string | null = null
  let firstError: WriteOperationError | null = null
  let startedCount = 0

  for (const start of starts) {
    // Without the round trip: `startTransferOperation` would answer it with the first refusal.
    const props = { ...start, mcpRequestId: undefined }
    const result = await startTransferOperation(props)
    if (!result.started) {
      firstError ??= result.error
      if (result.error.type === 'archive_needs_password') deps.onStartRefused(props, result.error)
      else refused.push({ props, error: result.error })
      continue
    }
    startedCount += 1
    if (firstOperationId === null) {
      firstOperationId = result.operationId
      // ❗ Now, not after the last one: starts can be slow, and rows picked meanwhile are for something else.
      createTransferPaneEffects(deps, () => starts[0]).dropSelectionAtBackgroundStart()
      if (mcpRequestId) answerOperationStarted(mcpRequestId, firstOperationId)
    }
    deps.watch(props, result.operationId)
  }

  log.info('Extracting in the background: {started} started of {total}', {
    started: startedCount,
    total: starts.length,
  })
  if (firstOperationId !== null) {
    showQueueBatchHandoffToast(
      tString('fileOperations.extract.startedToast', { countText: formatInteger(startedCount), count: startedCount }),
      firstOperationId,
    )
  } else if (mcpRequestId && firstError !== null) {
    answerOperationRefused(mcpRequestId, firstError, 'copy')
  }
  if (refused.length > 0) addToast(refusedToast(refused), { level: 'warn', dismissal: 'persistent' })
}

/** Which archives didn't start, a line each, and why when one reason covers them all. */
function refusedToast(refused: RefusedStart[]): string {
  const count = refused.length
  const names = refused
    .slice(0, NAMED_REFUSALS)
    .map(({ props }) => shownName(lastName(props.sourcePaths[0]) || props.sourcePaths[0]))
  const more = count - names.length
  const oneReason = refused.every(({ error }) => error.type === refused[0].error.type)
  return [
    tString('fileOperations.extract.refusedToast', { countText: formatInteger(count), count }),
    ...names,
    ...(more > 0
      ? [tString('fileOperations.lockedSources.moreItems', { countText: formatInteger(more), count: more })]
      : []),
    ...(oneReason ? [plainText(getUserFriendlyMessage(refused[0].error, 'copy').message)] : []),
  ].join('\n')
}
