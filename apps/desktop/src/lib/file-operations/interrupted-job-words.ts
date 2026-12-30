/**
 * What the message after a crash says about each kind of job: what happened, how the files are now, and
 * what to do. Every sentence is true for a crash, a force quit, and a power cut, and says no more than the
 * job's own code makes sure of: DETAILS § "The message after a crash".
 */

import type { InterruptedJob, OperationItems } from '#lib/ipc/bindings.js'
import { tString } from '#lib/intl/messages.svelte.js'
import { itemsPhrase, operationVerb, shownLocation } from './queue/row-items'
import { reversalLabelKey, rollbackConfirmVariant } from './reversal-wording'

/** The jobs with sentences of their own. A rename, a tag change, and the like share `other`. */
type CutOffKind =
  | 'copy'
  | 'extract'
  | 'move'
  | 'delete'
  | 'trash'
  | 'compress'
  | 'archiveEdit'
  | 'sync'
  | 'undo'
  | 'other'

/** How many jobs the message names before "and N more". */
export const JOBS_NAMED = 3

function kindOf(job: InterruptedJob): CutOffKind {
  if (job.reverses !== null) return 'undo'
  if (job.extracts) return 'extract'
  // A copy or a move into a zip, or a change inside one: the zip changes as a whole.
  if (job.summary.items !== null && job.summary.items.zipEdit !== null) return 'archiveEdit'
  switch (job.operationType) {
    case 'copy':
    case 'move':
    case 'delete':
    case 'trash':
    case 'compress':
    case 'sync':
      return job.operationType
    case 'archive_edit':
      return 'archiveEdit'
    case 'rename':
    case 'create_folder':
    case 'create_file':
    case 'tag':
    case 'attributes':
    case 'edit':
      return 'other'
  }
}

/** One file by the starter's word. ❗ One item of an unknown kind may be a folder, whose files land one by one. */
function isLoneFile(items: OperationItems | null): boolean {
  return items !== null && items.count === 1 && items.kinds !== null && items.kinds.files === 1
}

/** "Copying", as the queue's row says it. */
function actionOf(job: InterruptedJob): string {
  if (job.reverses !== null) return tString(reversalLabelKey(rollbackConfirmVariant(job.reverses), null))
  if (job.extracts) return tString('operationLog.interrupted.extracting')
  return operationVerb({ operationType: job.operationType, items: job.summary.items })
}

function whatOf(job: InterruptedJob): string {
  const { items, source } = job.summary
  return items === null ? shownLocation(source ?? '') : itemsPhrase(items)
}

/** Where it went, or for a change inside a zip, the zip. */
function placeOf(job: InterruptedJob): string {
  const { items, destination } = job.summary
  const place = items === null ? destination : (items.to ?? (items.zipEdit === null ? null : items.from))
  return shownLocation(place ?? '')
}

/** One job in a few words: "Copying: trip.mov, to Backup/Movies". ❗ Holds file names: ❌ never a log line. */
export function jobLine(job: InterruptedJob): string {
  const [action, what] = [actionOf(job), whatOf(job)]
  if (what === '') return action
  const place = job.summary.items === null || job.summary.items.to !== null ? placeOf(job) : ''
  return place === ''
    ? tString('operationLog.interrupted.job', { action, what })
    : tString('operationLog.interrupted.jobTo', { action, what, place })
}

export function cutOffTitle(job: InterruptedJob): string {
  return tString('operationLog.interrupted.titleOne', { action: actionOf(job) })
}

/** What happened, as a whole sentence. */
export function whatHappened(job: InterruptedJob): string {
  const [what, place] = [whatOf(job), placeOf(job)]
  const kind = kindOf(job)
  // One from before the log noted what a job does has no place to name.
  const isNamed = kind === 'delete' || (place !== '' && kind !== 'undo')
  return tString('operationLog.interrupted.happened', {
    kind: isNamed && what !== '' ? kind : 'other',
    what,
    place,
    job: jobLine(job),
  })
}

/** How the files are now, and what to do. */
export function whatNow(job: InterruptedJob): string {
  const kind = kindOf(job)
  const isLone = isLoneFile(job.summary.items)
  return tString('operationLog.interrupted.next', {
    state: kind === 'copy' && isLone ? 'copyOne' : kind === 'move' && isLone ? 'moveOne' : kind,
    skipAll: tString('fileOperations.transferProgress.conflictSkipAll'),
  })
}

/** Whether the operation log is the next step. Elsewhere the message says it all. */
export function logHelpsMost(jobs: InterruptedJob[]): boolean {
  return jobs.length > 1 || jobs.some((job) => job.reverses !== null)
}
