/**
 * The progress dialog's half of the summary: when it shows, what its Retry can do right now, and its
 * keys. The dialog stays the view of the operation; this owns only what the summary adds.
 */

import type { RetryOf, WriteCompleteEvent } from '#lib/ipc/bindings.js'
import type { TransferOperationType } from '#lib/file-explorer/types.js'
import { openOperationLog } from '#lib/operation-log/operation-log-trigger.svelte.js'
import { getMainWindowOperationRows } from '../queue/main-window-operations.svelte'
import type { FolderNames } from '../queue/row-items'
import { noteSummaryRead } from '../foreground-operation.svelte'
import { answerDecisionKey, DECISION_KEYS_ARM_MS, ERROR_KEYS } from '../decision-keys'
import { factsOfEvent } from './partly-done-wording'
import { showStartedRetry } from './started-retries'
import { createStayedRetry } from './stayed-retry.svelte'

export interface PartlyDoneViewInputs {
  operationId: () => string | null
  operationType: () => TransferOperationType
  done: () => { event: WriteCompleteEvent } | null
  /** Set when the operation is a Retry itself: then its end shows even with nothing left. */
  retryOf: () => RetryOf | null
  paths: () => { source: string; destination: string | null }
  /** What the dialog calls the two folders, for the Retry's own dialog. */
  names: () => FolderNames
  close: () => void
}

export function createPartlyDoneView(inputs: PartlyDoneViewInputs) {
  const list = () => inputs.done()?.event.notTransferred ?? null
  const shown = $derived(inputs.done() !== null && (list() !== null || inputs.retryOf() !== null))

  const retry = createStayedRetry({
    operationId: inputs.operationId,
    operationType: inputs.operationType,
    onStarted: (operationId) => {
      const { source, destination } = inputs.paths()
      const names = inputs.names()
      // An extract's Retry is a copy of the entries that stayed, and both say "copy".
      const operationType = inputs.operationType()
      const retryOf = wholeJob()
      // ❗ Close first: Show refuses while a dialog is up. And read every input before it: they're the
      // dialog's props, which are gone the moment it closes.
      inputs.close()
      showStartedRetry({
        operationId,
        operationType,
        sourcePath: source,
        destinationPath: destination,
        names,
        reverses: null,
        zipEdit: null,
        retryOf,
      })
    },
  })

  /** The job the next Retry takes the rest of: this one, or the one this one was a Retry of. */
  function wholeJob(): RetryOf | null {
    const event = inputs.done()?.event
    if (!event) return null
    const first = inputs.retryOf()
    const { total, done } = factsOfEvent(event, first)
    return first === null ? { total, done } : { total: first.total, done: first.done + done }
  }

  /** The queue keeps the job's row once it settled, a moment after the summary is up, and the row's word
   *  on whether it can start again is the backend's. */
  const retryState = $derived.by((): 'hidden' | 'waiting' | 'ready' | 'starting' => {
    if (list()?.retryMayHelp !== true) return 'hidden'
    if (retry.starting) return 'starting'
    const id = inputs.operationId()
    const row = getMainWindowOperationRows().find(({ snapshot }) => snapshot.operationId === id)
    if (row?.snapshot.status !== 'partly_done') return 'waiting'
    return row.snapshot.canRetry ? 'ready' : 'hidden'
  })

  /** The summary can come up mid-keystroke, so R waits a moment, as in the stop dialog. */
  let armed = $state(false)
  $effect(() => {
    if (!shown) return
    const id = inputs.operationId()
    if (id !== null) noteSummaryRead(id)
    const timer = setTimeout(() => {
      armed = true
    }, DECISION_KEYS_ARM_MS)
    return () => {
      clearTimeout(timer)
    }
  })

  function pressRetry(): void {
    if (retryState === 'ready') void retry.press()
  }

  return {
    get shown(): boolean {
      return shown
    },
    /** Some files stayed, so the title has the triangle. */
    get leftFiles(): boolean {
      return shown && list() !== null
    },
    get retry() {
      return retryState
    },
    get refusal(): string | null {
      return retry.refusal
    },
    pressRetry,
    /** R retries; Return closes, as every done state does. Whether the key was R. */
    handleKeydown(event: KeyboardEvent): boolean {
      if (!shown || !armed) return false
      const retryKey = { key: ERROR_KEYS.retry, enabled: retryState === 'ready', run: pressRetry }
      return answerDecisionKey(event, [retryKey], 'Enter')
    },
    /** Opens the operation log on this job, in the dialog's place. */
    showInLog: (): void => {
      const opId = inputs.operationId()
      inputs.close()
      if (opId !== null) void openOperationLog({ startOpId: opId })
    },
  }
}
