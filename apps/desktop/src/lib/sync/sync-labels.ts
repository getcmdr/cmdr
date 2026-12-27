/**
 * The words and glyphs of Synchronize folders: what a row's arrow shows and says, how a pair
 * compares, and why an action, a guard, or a command didn't go. Every backend answer is typed
 * (`crates/cmdr-sync`: nothing there produces prose), so this is the one place it becomes text.
 */

import { tString } from '#lib/intl/messages.svelte.js'
import { formatInteger } from '#lib/intl/number-format.js'
import { joinSentences } from '#lib/intl/sentence-join.js'
import type { MessageKey } from '#lib/intl/keys.gen.js'
import { hiddenLinksMessage } from '#lib/file-operations/transfer/share-link-error-messages.js'
import { withoutEscapes } from '#lib/path/escape.js'
import { lastName } from '#lib/path/grammar.js'
import { plainText } from '#lib/utils/plain-text.js'
import type { IconName } from '#lib/ui/icons/icon-map.js'
import type {
  ActionRefusal,
  GuardRefusal,
  ModeDeviation,
  PlanAction,
  SyncError,
  SyncMode,
  SyncReview,
  SyncRow,
  SyncWarning,
  UndecidedReason,
  Verdict,
} from '#lib/tauri-commands/sync.js'

/** How the arrow column draws a row's action: a glyph, its tone, and which edge it leans to. */
export interface ActionGlyph {
  icon: IconName
  /**
   * `toRight` green and `toLeft` blue (the show filters' → and ← wear the same), `delete` danger,
   * `attention` warning, `quiet` tertiary. Never the only cue.
   */
  tone: 'toRight' | 'toLeft' | 'delete' | 'attention' | 'quiet'
  /** A delete leans to the side it deletes on, so `×` reads as "this side goes". */
  lean: 'left' | 'right' | 'center'
}

/** The glyph for a row: → ← for copies, × for deletes, = for equal, · for nothing or skip, ? undecided. */
export function actionGlyph(row: Pick<SyncRow, 'action' | 'verdict'>): ActionGlyph {
  switch (row.action) {
    case 'copyToRight':
      return { icon: 'arrow-right', tone: 'toRight', lean: 'center' }
    case 'copyToLeft':
      return { icon: 'arrow-left', tone: 'toLeft', lean: 'center' }
    case 'deleteLeft':
      return { icon: 'x', tone: 'delete', lean: 'left' }
    case 'deleteRight':
      return { icon: 'x', tone: 'delete', lean: 'right' }
    case 'undecided':
      return { icon: 'circle-question-mark', tone: 'attention', lean: 'center' }
    case 'skip':
      return { icon: 'dot', tone: 'quiet', lean: 'center' }
    case 'nothing':
      return { icon: row.verdict === 'equal' ? 'equal' : 'dot', tone: 'quiet', lean: 'center' }
  }
}

const ACTION_KEYS: Readonly<Record<PlanAction, MessageKey>> = {
  nothing: 'sync.action.nothing',
  copyToRight: 'sync.action.copyToRight',
  copyToLeft: 'sync.action.copyToLeft',
  deleteLeft: 'sync.action.deleteLeft',
  deleteRight: 'sync.action.deleteRight',
  skip: 'sync.action.skip',
  undecided: 'sync.action.undecided',
}

export function actionWords(action: PlanAction): string {
  return tString(ACTION_KEYS[action])
}

const VERDICT_KEYS: Readonly<Record<Verdict, MessageKey>> = {
  leftOnly: 'sync.verdict.leftOnly',
  rightOnly: 'sync.verdict.rightOnly',
  equal: 'sync.verdict.equal',
  leftNewer: 'sync.verdict.leftNewer',
  rightNewer: 'sync.verdict.rightNewer',
  differs: 'sync.verdict.differs',
  typeConflict: 'sync.verdict.typeConflict',
  unknown: 'sync.verdict.unknown',
  contentPending: 'sync.verdict.contentPending',
}

export function verdictWords(verdict: Verdict): string {
  return tString(VERDICT_KEYS[verdict])
}

/** Which side a verdict favors, for the name tint: the newer copy, or the only one. */
export function winningSide(verdict: Verdict): 'left' | 'right' | null {
  if (verdict === 'leftOnly' || verdict === 'leftNewer') return 'left'
  if (verdict === 'rightOnly' || verdict === 'rightNewer') return 'right'
  return null
}

/** A verdict the person should look at: a type conflict, or one the comparison couldn't see into. */
export function isTroubleVerdict(verdict: Verdict): boolean {
  return verdict === 'typeConflict' || verdict === 'unknown'
}

/** Why `sync_set_action` kept a row as it was. */
export function refusalText(refusal: ActionRefusal): string {
  switch (refusal.type) {
    case 'compareOnly':
      return tString('sync.refusal.compareOnly')
    case 'noEntry':
      return tString('sync.refusal.noEntry', { side: refusal.side })
    case 'unknownEntry':
      return tString('sync.refusal.unknownEntry')
    case 'notAChoice':
      return tString('sync.refusal.notAChoice')
  }
}

const MODE_KEYS: Readonly<Record<SyncMode, MessageKey>> = {
  compareOnly: 'sync.mode.compareOnly',
  bothWays: 'sync.mode.bothWays',
  updateRight: 'sync.mode.updateRight',
  mirrorRight: 'sync.mode.mirrorRight',
}

/** A mode's name, as its segment in the Mode control says it. */
export function modeWords(mode: SyncMode): string {
  return tString(MODE_KEYS[mode])
}

const UNDECIDED_KEYS: Readonly<Record<UndecidedReason, MessageKey>> = {
  noClearWinner: 'sync.undecided.noClearWinner',
  rightIsNewer: 'sync.undecided.rightIsNewer',
  notComparedYet: 'sync.undecided.notComparedYet',
  detailsMissing: 'sync.undecided.detailsMissing',
  kindsDiffer: 'sync.undecided.kindsDiffer',
  insideKindsDiffer: 'sync.undecided.insideKindsDiffer',
  folderNotRead: 'sync.undecided.folderNotRead',
  contentUnreadable: 'sync.undecided.contentUnreadable',
  nameOutOfReach: 'sync.undecided.nameOutOfReach',
}

/** Why a row shows `?` (or couldn't be compared), from the backend's typed reason. */
export function undecidedText(reason: UndecidedReason): string {
  return tString(UNDECIDED_KEYS[reason])
}

/**
 * Which promise of the mode the person's changes break, and why: what the Mode control's warning
 * sign and the review both say. One sentence per broken promise.
 */
export function deviationText(deviation: ModeDeviation): string {
  const sentences: string[] = []
  if (deviation.removes > 0) {
    sentences.push(
      tString('sync.deviation.removes', {
        count: deviation.removes,
        countText: formatInteger(deviation.removes),
        mode: modeWords(deviation.mode),
      }),
    )
  }
  if (deviation.copiesToLeft > 0) {
    sentences.push(
      tString('sync.deviation.copiesToLeft', {
        count: deviation.copiesToLeft,
        countText: formatInteger(deviation.copiesToLeft),
      }),
    )
  }
  if (deviation.unmirrored > 0) {
    sentences.push(
      tString('sync.deviation.unmirrored', {
        count: deviation.unmirrored,
        countText: formatInteger(deviation.unmirrored),
      }),
    )
  }
  return joinSentences(sentences)
}

/** The deviation the review's guards carry, or `null` while the person's changes keep the mode's promise. */
export function modeDeviationOf(review: SyncReview | null): ModeDeviation | null {
  const warning = review?.guards.warnings.find((w) => w.type === 'modeDeviation')
  return warning?.type === 'modeDeviation' ? warning : null
}

/**
 * How many deletes past the limit a person may accept for this plan, both sides together, or `null`
 * where their word wouldn't let it start: nothing is refused, or something else is too. Which
 * refusals a word lifts is the backend's rule (`session_start.rs`); this is what the switch offers.
 */
export function removalsToAcceptOf(review: SyncReview | null): number | null {
  const refusals = review?.guards.refusals ?? []
  let count = 0
  for (const refusal of refusals) {
    if (refusal.type !== 'tooManyRemovals') return null
    count += refusal.removing
  }
  return refusals.length === 0 ? null : count
}

/** A command's typed answer as the line above the list (or in place of it, for a side that can't open). */
export function problemText(error: SyncError): string {
  if (isSideProblem(error)) return sideProblemText(error)
  if (error.type === 'actionRefused') return refusalText(error.refusal)
  if (error.type === 'guardRefused') {
    return error.refusals.length > 0 ? guardText(error.refusals[0]) : tString('sync.problem.couldntStart')
  }
  // Two look-alike files never start, however often it's tried: say what the transfers say.
  if (error.type === 'couldntStart' && error.error.type === 'shares_its_name') {
    return joinSentences([
      tString('errors.write.sharesItsName.message', { name: withoutEscapes(lastName(error.error.path)) }),
      tString('errors.write.sharesItsName.suggestion'),
    ])
  }
  if (error.type === 'couldntStart' && error.error.type === 'folders_may_be_links') {
    const { message, suggestion } = hiddenLinksMessage(error.error)
    return joinSentences([plainText(message), suggestion])
  }
  // Never a matter of trying again either. The dialog's own look (`rootsOverlap`) found nothing, so a link hides it.
  if (error.type === 'couldntStart' && error.error.type === 'destination_inside_source') {
    return tString('sync.problem.linkIntoTheOther')
  }
  return tString(PLAIN_PROBLEM_KEYS[error.type])
}

type PlainProblem = Exclude<SyncError, SideProblem | { type: 'actionRefused' | 'guardRefused' }>

/** The answers worded by their kind alone. A `Record` over the type, so a new variant is a compile error here. */
const PLAIN_PROBLEM_KEYS: Readonly<Record<PlainProblem['type'], MessageKey>> = {
  sessionNotFound: 'sync.problem.ended',
  notReady: 'sync.problem.ended',
  unknownItem: 'sync.problem.ended',
  busy: 'sync.problem.busy',
  cancelled: 'sync.problem.cancelled',
  setAsideFolder: 'sync.problem.setAsideFolder',
  staleRows: 'sync.problem.staleRows',
  rootsOverlap: 'sync.problem.rootsOverlap',
  reviewChanged: 'sync.problem.reviewChanged',
  nothingToDo: 'sync.problem.nothingToDo',
  couldntStart: 'sync.problem.couldntStart',
  internal: 'sync.problem.internal',
}

type SideProblem = Extract<SyncError, { type: 'volumeNotFound' | 'rootUnreadable' | 'invalidPath' | 'tooLarge' }>

const SIDE_PROBLEM_KEYS: Readonly<Record<SideProblem['type'], MessageKey>> = {
  volumeNotFound: 'sync.problem.volumeNotFound',
  rootUnreadable: 'sync.problem.rootUnreadable',
  invalidPath: 'sync.problem.invalidPath',
  tooLarge: 'sync.problem.tooLarge',
}

function sideProblemText(error: SideProblem): string {
  return tString(SIDE_PROBLEM_KEYS[error.type], { side: error.side })
}

/** Whether an open answer means a side can't be compared at all (the list's place shows it). */
export function isSideProblem(error: SyncError): error is SideProblem {
  return error.type in SIDE_PROBLEM_KEYS
}

/** What stops a run, on the review step. */
export function guardText(refusal: GuardRefusal): string {
  switch (refusal.type) {
    case 'tooManyRemovals':
      return tString('sync.guard.tooManyRemovals', {
        side: refusal.side,
        removingText: formatInteger(refusal.removing),
        totalText: formatInteger(refusal.total),
        limitText: formatInteger(refusal.limitPercent),
      })
    case 'emptySideWouldMirror':
      return tString('sync.guard.emptySideWouldMirror', { side: refusal.side })
    case 'readOnlyTarget':
      return tString('sync.guard.readOnlyTarget', { side: refusal.side })
    case 'rootInsideRoute':
      return tString('sync.guard.rootInsideRoute', { side: refusal.side, route: refusal.route })
    case 'rootsOverlap':
      return tString('sync.guard.rootsOverlap')
    case 'actionOutsideMode':
      return tString('sync.guard.actionOutsideMode', {
        count: refusal.count,
        countText: formatInteger(refusal.count),
      })
  }
}

/**
 * A caution the review shows that its groups don't already say, or `null`. Older-overwrites-newer
 * and permanent deletes ARE groups there (with their notes), so they don't repeat as warnings.
 */
export function warningText(warning: SyncWarning): string | null {
  switch (warning.type) {
    case 's3DatesAreUploadTimes':
      return tString('sync.warning.s3DatesAreUploadTimes', { side: warning.side })
    case 'unreadableFolders':
      return tString('sync.warning.unreadableFolders', {
        count: warning.count,
        countText: formatInteger(warning.count),
      })
    case 'modeDeviation':
      return deviationText(warning)
    case 'olderOverwritesNewer':
    case 'permanentDeletes':
      return null
  }
}
