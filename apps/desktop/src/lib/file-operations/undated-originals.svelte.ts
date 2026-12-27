/**
 * The main window's host for "Delete the originals?": what a finished move left because its device
 * gives no dates, so Cmdr couldn't tell whether an original changed since it was copied (#2552).
 *
 * It listens to every `write-complete` and asks once per move, whichever window or dialog started it
 * and whether it ran in the queue. The `fileOperations.undatedOriginals` setting may answer instead.
 * ❗ This side sends the move's id and the answer, ❌ never a path: which originals may go is the
 * engine's own record, and it looks at each once more. It also refuses to delete by the setting what
 * an agent's move left, and then the person is asked. Backend half:
 * `crates/cmdr-operations/src/delete/undated_originals.rs`.
 *
 * ❗ Closing the question any way at all keeps them. When it asks and what it waits behind is
 * `parked-question.svelte.ts`'s.
 */

import { untrack } from 'svelte'
import {
  answerUndatedOriginals,
  onWriteComplete,
  type UndatedOriginalsAnswer,
  type UndatedOriginalsOutcome,
  type WriteCompleteEvent,
} from '#lib/tauri-commands/index.js'
import { tString } from '#lib/intl/messages.svelte.js'
import { joinSentences } from '#lib/intl/sentence-join.js'
import { formatInteger } from '#lib/intl/number-format.js'
import { getAppLogger } from '#lib/logging/logger.js'
import { getSetting, setSetting } from '#lib/settings/index.js'
import { addToast } from '#lib/ui/toast/index.js'
import { isAnySoftDialogOpenBesidesAll } from '#lib/ui/open-dialogs.svelte.js'
import { getForegroundOperationId } from './foreground-operation.svelte'
import { getOperationSessions } from './operation-session/window-operation-sessions.svelte'
import { createParkedQuestionHost, type ParkedQuestionEvent, type ParkedQuestionPrompt } from './parked-question.svelte'

const log = getAppLogger('undated-originals')

/** One move's question. */
export interface UndatedOriginalsQuestion extends ParkedQuestionEvent {
  /** How many originals wait for the answer. */
  count: number
  /** The folder they're in, the first one where there are `severalFolders`. */
  folderName: string
  severalFolders: boolean
}

/** What the prompt renders. */
export type UndatedOriginalsPrompt = ParkedQuestionPrompt<UndatedOriginalsQuestion>

const host = createParkedQuestionHost<UndatedOriginalsQuestion>({
  log,
  label: 'undated-originals',
  // The move is over, so its own progress dialog is about to close: asking behind it would hand the
  // keyboard back to the pane while the question is up.
  isBusy: () => isAnySoftDialogOpenBesidesAll(['undated-originals']),
  onHeld: (question) => {
    if (getForegroundOperationId() === question.operationId) return
    log.info('A move is waiting to ask about its originals; asking once the open dialog closes')
    addToast(tString('fileOperations.undatedOriginals.heldToast'), { level: 'info', timeoutMs: 10000 })
  },
  outlivesOperation: true,
})

/** The question on screen, or `null`. Reactive. */
export function getUndatedOriginalsPrompt(): UndatedOriginalsPrompt | null {
  return host.prompt()
}

/** An answer is in flight. Reactive. */
export function isAnsweringUndatedOriginals(): boolean {
  return host.isAnswering()
}

/** "Keep them". `always`: the box was ticked. */
export async function keepUndatedOriginals(always: boolean): Promise<void> {
  if (always) setSetting('fileOperations.undatedOriginals', 'keep')
  await host.answer('keep', (operationId) => send(operationId, 'keep'))
}

/** "Delete them". `always`: the box was ticked. */
export async function deleteUndatedOriginals(always: boolean): Promise<void> {
  if (always) setSetting('fileOperations.undatedOriginals', 'delete')
  await host.answer('delete', (operationId) => send(operationId, 'delete'))
}

/** Escape, the close button, or a dialog that broke: they stay, and ❌ no setting is stored. */
export async function dismissUndatedOriginals(): Promise<void> {
  await host.answer('keep, by closing', (operationId) => send(operationId, 'keep'))
}

async function send(operationId: string, answer: UndatedOriginalsAnswer): Promise<UndatedOriginalsOutcome> {
  const outcome = await answerUndatedOriginals(operationId, answer)
  if (outcome.kind === 'deleting') followDelete(outcome.operationId)
  if (outcome.kind === 'nothingWaits' && answer !== 'keep') {
    addToast(tString('fileOperations.undatedOriginals.noLongerKnown'), { level: 'warn', timeoutMs: 10000 })
  }
  return outcome
}

/** Says what the delete did once it's done: how many went, and how many stayed. A stop or a refusal
 *  has its own surfaces, like any background job's. */
function followDelete(operationId: string): void {
  const registry = getOperationSessions()
  if (registry === null) return
  const session = registry.acquire(operationId)
  let done = false
  const stop = $effect.root(() => {
    $effect(() => {
      const outcome = session.outcome
      if (outcome === null || done) return
      done = true
      untrack(() => {
        if (outcome.kind === 'complete') sayWhatWent(outcome.event)
      })
      // Once this effect run is over: it can't tear down its own root.
      queueMicrotask(() => {
        stop()
        registry.release(operationId)
      })
    })
  })
}

function sayWhatWent({ filesProcessed, filesSkipped }: WriteCompleteEvent): void {
  const gone = Math.max(0, filesProcessed - filesSkipped)
  const counted = (count: number) => ({ count, countText: formatInteger(count) })
  const sentences: string[] = []
  if (gone > 0) sentences.push(tString('fileOperations.undatedOriginals.deleted', counted(gone)))
  if (filesSkipped > 0) sentences.push(tString('fileOperations.undatedOriginals.stayed', counted(filesSkipped)))
  if (sentences.length === 0) return
  addToast(joinSentences(sentences), { level: filesSkipped > 0 ? 'warn' : 'info', timeoutMs: 10000 })
}

async function handleComplete({ operationId, appearedDuringMove: left }: WriteCompleteEvent): Promise<void> {
  if (!left || left.undatedCount === 0) return
  const question: UndatedOriginalsQuestion = {
    operationId,
    count: left.undatedCount,
    folderName: left.folderName,
    severalFolders: left.folderCount > 1,
  }
  const setting = getSetting('fileOperations.undatedOriginals')
  log.info('Op={operationId} left {count} undated original(s); the setting says {setting}', {
    operationId,
    count: left.undatedCount,
    setting,
  })
  if (setting !== 'ask') {
    try {
      const outcome = await send(operationId, setting === 'delete' ? 'delete_as_always' : 'keep')
      if (outcome.kind !== 'askThePerson') return
    } catch (error) {
      log.warn('Could not answer for op={operationId} by the setting; asking: {error}', { operationId, error })
      if (setting === 'keep') return
    }
  }
  host.ask(question)
}

/** Starts listening. Idempotent; call {@link stopUndatedOriginalsHost} on teardown. */
export async function startUndatedOriginalsHost(): Promise<void> {
  await host.start(onWriteComplete, (event) => void handleComplete(event))
}

/** Drops the listener and every question; what they asked about stays. */
export function stopUndatedOriginalsHost(): void {
  host.stop()
}
