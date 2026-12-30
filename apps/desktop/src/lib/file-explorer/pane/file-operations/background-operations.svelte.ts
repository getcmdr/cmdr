/**
 * Operations this window runs in the BACKGROUND: started there straight from a
 * setup dialog (F2 or its Background button, #381), or sent there from the
 * progress dialog (its Queue button, its F2, auto-queue, or a close).
 *
 * A background start mounts NO modal, not even for a frame: it starts through
 * the same `startTransferOperation` the progress dialog uses, minus the
 * foreground claim, so the progress slot stays free and a second F5 opens at
 * once. Without a claim, a clash in the job is the main window's conflict host's
 * to ask (`#lib/file-operations/operation-conflict.svelte.ts`), exactly as for
 * any backgrounded job: F2 never means "overwrite silently".
 *
 * What it still owes the person, and nothing more (`transfer/DETAILS.md` §
 * "Starting in the background"):
 *
 * - **A refused start** (the backend said no before anything ran) goes to the
 *   owner, which opens the error dialog with a Retry. Nothing else would say it.
 * - **An archive password.** A copy out of an encrypted zip stops with
 *   `archive_needs_password`, which the backend does NOT retain as a failure: it
 *   is a question, and the progress dialog is normally who asks it. With no
 *   dialog, this module keeps the operation's session until its outcome lands
 *   and hands that one outcome to the owner, which raises the prompt.
 * - **A completion** goes to the owner too, which raises a trash's Undo toast
 *   (the reason trash is offered here at all) and stays quiet for the rest.
 * - **Where a file is that the person can't see anymore.** An operation stopped from the queue
 *   window says which originals couldn't go back to their names, and a trash names what may be
 *   deleted for good, however it ended.
 * - **Everything else is ambient**, as for any backgrounded job: the queue
 *   window and the corner chip show it, a retained failure raises the failure
 *   toast, and the file watcher updates the panes. No rename editor for a
 *   duplicate, no selection restore on cancel.
 */

import { untrack } from 'svelte'
import { tString } from '#lib/intl/messages.svelte.js'
import { getAppLogger } from '#lib/logging/logger.js'
import { dismissQueueHandoffToast, showQueueHandoffToast } from '#lib/file-operations/queue/queue-handoff-toast.js'
import { completionPayload } from '#lib/file-operations/transfer/completion-payload.js'
import { startTransferOperation } from '#lib/file-operations/transfer/transfer-dispatch.js'
import { getForegroundOperationId } from '#lib/file-operations/foreground-operation.svelte.js'
import { raiseCancelKeptToast } from '#lib/file-operations/transfer/cancel-rollback-toast.js'
import { raiseMayBeDeletedToast } from '#lib/file-operations/delete/may-be-deleted-toast.js'
import { getOperationSessions } from '#lib/file-operations/operation-session/window-operation-sessions.svelte.js'
import type { OperationOutcome } from '#lib/file-operations/operation-session/operation-session.svelte.js'
import { lastOwnPress, type OwnPress } from '#lib/ui/own-press.js'
import { createTransferPaneEffects, type TransferPaneEffectsDeps } from './transfer-pane-effects'
import { startExtracts } from './extract-starts'
import { transferOpLabel } from './transfer-op-label'
import type { WriteOperationError } from '../../types'
import type { TransferCompletePayload, TransferProgressPropsData } from '../dialogs/dialog-props'

const log = getAppLogger('fileExplorer')

/** The one `write-error` a background job hands back to the window. */
export type ArchiveNeedsPasswordError = Extract<WriteOperationError, { type: 'archive_needs_password' }>

export interface BackgroundOperationsDeps extends TransferPaneEffectsDeps {
  /** The backend refused the start before anything ran. `press` is the person's own press that
   *  started it, or `null` when none did (`#lib/ui/own-press.ts`). */
  onStartRefused: (props: TransferProgressPropsData, error: WriteOperationError, press: OwnPress | null) => void
  /** A background job stopped to ask for its archive's password. `press` as in `onStartRefused`. */
  onNeedsPassword: (
    props: TransferProgressPropsData,
    error: ArchiveNeedsPasswordError,
    operationId: string,
    press: OwnPress | null,
  ) => void
  /** A background job finished. The owner decides what, if anything, it says. */
  onCompleted: (props: TransferProgressPropsData, payload: TransferCompletePayload, operationId: string) => void
}

/** The person's press behind a start beginning now: none when a tool started it. */
function pressBehind(props: TransferProgressPropsData): OwnPress | null {
  return props.initiator === 'user' ? lastOwnPress() : null
}

export function createBackgroundOperations(deps: BackgroundOperationsDeps) {
  /** Operations this module is watching, until a beat after their outcome: long
   *  enough for any other view of the same operation (Show) reacting to that
   *  outcome to ask `watches` and leave the password stop to this module. */
  // eslint-disable-next-line svelte/prefer-svelte-reactivity -- bookkeeping read on demand by `watches`, never rendered or tracked
  const watched = new Set<string>()

  /**
   * Holds `operationId`'s session until its outcome lands, then lets go. An
   * archive-password stop and a completion are passed on, and a file the person can't
   * see anymore is named here; the rest of an ending has its ambient surface.
   */
  function watch(props: TransferProgressPropsData, operationId: string, press = pressBehind(props)): void {
    const registry = getOperationSessions()
    if (registry === null) {
      // The window's sessions start at init, before any dialog can confirm, so
      // this is a teardown race. The job runs on; only a password stop goes
      // unasked, and the queue window still lists it.
      log.warn('No operation sessions to watch the background op={operationId} with', { operationId })
      return
    }
    const session = registry.acquire(operationId)
    watched.add(operationId)
    let done = false

    const finish = (outcome: OperationOutcome): void => {
      done = true
      // Let the effect run finish, and every other view's reaction to the same
      // outcome, before tearing the root down and forgetting the id.
      queueMicrotask(() => {
        stopWatching()
        registry.release(operationId)
        watched.delete(operationId)
      })
      if (outcome.kind === 'error' && outcome.event.error.type === 'archive_needs_password') {
        // The job is over, and its retry is a new one with a toast of its own.
        dismissQueueHandoffToast(operationId)
        deps.onNeedsPassword(props, outcome.event.error, operationId, press)
      } else if (outcome.kind === 'error') {
        raiseMayBeDeletedToast(outcome.event.mayBeDeleted ?? null)
      } else if (outcome.kind === 'cancelled') {
        // A dialog that shows it says this itself, once its own alert is answered.
        if (getForegroundOperationId() !== operationId) raiseCancelKeptToast(outcome.event)
      } else if (outcome.kind === 'complete') {
        deps.onCompleted(props, completionPayload(outcome.event), operationId)
      }
    }

    const stopWatching = $effect.root(() => {
      $effect(() => {
        const outcome = session.outcome
        if (outcome === null || done) return
        untrack(() => {
          finish(outcome)
        })
      })
    })
  }

  /**
   * Starts `props` in the background: no modal, no foreground claim, no queue
   * window. On success a quiet toast says where the job went (with a button to
   * the queue), and the source pane's selection is dropped, as a Queue press does.
   *
   * `keepsSelection`: a start nobody pressed a key for ("Move into the archive" trashing its
   * originals, minutes later). What's selected by then was picked for something else.
   */
  async function start(props: TransferProgressPropsData, { keepsSelection = false } = {}): Promise<void> {
    // A permanent delete is the one operation nothing undoes, so it never starts
    // where nobody watches it. No caller sends one (the delete dialog's background
    // path builds a trash, Queue doesn't flag a delete); this holds the line.
    if (props.operationType === 'delete') {
      log.error('Refused to start a permanent delete in the background; it needs its progress dialog')
      return
    }
    // Before the round trip: what's pressed during it isn't what started this.
    const press = keepsSelection ? null : pressBehind(props)
    log.info('{op} starting in the background', { op: transferOpLabel(props.operationType) })
    const result = await startTransferOperation(props)
    if (!result.started) {
      deps.onStartRefused(props, result.error, press)
      return
    }
    if (!keepsSelection) createTransferPaneEffects(deps, () => props).dropSelectionAtBackgroundStart()
    showQueueHandoffToast(tString('fileOperations.backgroundStart.startedToast'), result.operationId)
    watch(props, result.operationId, press)
  }

  return {
    start,
    /** Starts what one confirm asked for (`startsFor`): one operation, or several archives to extract,
     *  each watched like any other background job. */
    startAll(starts: TransferProgressPropsData[]): Promise<void> {
      if (starts.length === 1) return start(starts[0])
      const press = pressBehind(starts[0])
      return startExtracts(starts, {
        ...deps,
        watch: (props, operationId) => {
          watch(props, operationId, press)
        },
        onStartRefused: (props, error) => {
          deps.onStartRefused(props, error, press)
        },
      })
    },
    watch: (props: TransferProgressPropsData, operationId: string): void => {
      watch(props, operationId)
    },
    /** Whether `operationId` is a background job this module asks for, so a view
     *  adopted onto it (Show) reports its password stop through the prompt
     *  rather than as a failure. */
    watches: (operationId: string): boolean => watched.has(operationId),
  }
}
