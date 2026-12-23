/**
 * The main window's host for "Cmdr couldn’t open this archive afterwards: make it anyway?".
 *
 * A compress that would run past a limit of Cmdr's own archive reader asks before it packs
 * anything (#2306): it emits `write-unopenable-archive` and parks until somebody answers Make it
 * anyway or, for a 7z whose items fit a zip, Make a zip, or cancels. An agent's compress never
 * asks. Backend half: `crates/cmdr-operations/src/unopenable_archive.rs`.
 *
 * When it asks, and what it waits behind, is the Locked question's rule (`locked-sources.svelte.ts`):
 * behind any open dialog but the asking compress's own progress dialog, with a quiet toast
 * meanwhile. The queue, the wait, and the reconcile are `parked-question.svelte.ts`'s.
 */

import {
  answerUnopenableArchive,
  cancelOperation,
  onWriteUnopenableArchive,
  type WriteUnopenableArchiveEvent,
} from '#lib/tauri-commands/index.js'
import { tString } from '#lib/intl/messages.svelte.js'
import { getAppLogger } from '#lib/logging/logger.js'
import { addToast } from '#lib/ui/toast/index.js'
import { isAnySoftDialogOpenBesidesAll } from '#lib/ui/open-dialogs.svelte.js'
import { getForegroundOperationId } from './foreground-operation.svelte'
import { createParkedQuestionHost, type ParkedQuestionPrompt } from './parked-question.svelte'

const log = getAppLogger('unopenable-archive')

/** What the prompt renders. */
export type UnopenableArchivePrompt = ParkedQuestionPrompt<WriteUnopenableArchiveEvent>

const host = createParkedQuestionHost<WriteUnopenableArchiveEvent>({
  log,
  label: 'unopenable-archive',
  isBusy: (asking) => {
    if (asking !== undefined && getForegroundOperationId() === asking.operationId) {
      return isAnySoftDialogOpenBesidesAll(['unopenable-archive', 'transfer-progress'])
    }
    return isAnySoftDialogOpenBesidesAll(['unopenable-archive'])
  },
  onHeld: () => {
    log.info('A compress is waiting to ask about its archive; asking once the open dialog closes')
    addToast(tString('fileOperations.unopenableArchive.heldToast'), { level: 'info', timeoutMs: 10000 })
  },
})

/** The question on screen, or `null`. Reactive. */
export function getUnopenableArchivePrompt(): UnopenableArchivePrompt | null {
  return host.prompt()
}

/** An answer is in flight. Reactive. */
export function isAnsweringUnopenableArchive(): boolean {
  return host.isAnswering()
}

/** "Make it anyway". Any outcome takes the question down: `not_asking` and `unknown_operation`
 *  mean the compress went on, or ended, without us. */
export async function makeUnopenableArchiveAnyway(): Promise<void> {
  await host.answer('make it anyway', (operationId) => answerUnopenableArchive(operationId, 'make_anyway'))
}

/** "Make a zip": the same items, in a zip beside where the 7z would have gone. */
export async function makeZipInstead(): Promise<void> {
  await host.answer('make a zip', (operationId) => answerUnopenableArchive(operationId, 'make_zip'))
}

/** Ends the compress through the ordinary cancel, which also drops its parked question on the
 *  backend, and with it anything already packed (it can ask partway). */
export async function cancelUnopenableArchivePrompt(): Promise<void> {
  await host.answer('cancel', cancelOperation)
}

/** Starts listening. Idempotent; call {@link stopUnopenableArchiveHost} on teardown. */
export async function startUnopenableArchiveHost(): Promise<void> {
  await host.start(onWriteUnopenableArchive, (event) => {
    log.info('Op={operationId} would make an archive past the {limit} limit; asking', {
      operationId: event.operationId,
      limit: event.limit,
    })
    host.ask(event)
  })
}

/** Drops the listener, the effect, and every question. */
export function stopUnopenableArchiveHost(): void {
  host.stop()
}
