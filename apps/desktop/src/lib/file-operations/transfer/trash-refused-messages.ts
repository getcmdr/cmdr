/**
 * What a refused trash says: why the OS turned the items down, and the way out. Shared by the
 * error dialog (`transfer-error-messages.ts`, which calls in here) and the toast beside a batch
 * that went in part.
 */
import type { WriteOperationError } from '#lib/file-explorer/types.js'
import { joinSentences } from '#lib/intl/sentence-join.js'
import type { TrashRefusalKind, TrashRefusedReason } from '#lib/ipc/bindings.js'
import { fdaIsMissing } from '#lib/onboarding/fda-status.svelte.js'
import { hasCapability } from '#lib/platform/index.js'
import { liveShortcut, w, type FriendlyErrorMessage } from './transfer-error-catalog'

/**
 * Whether a missing Full Disk Access grant is a plausible explanation for a refusal,
 * and so whether a surface may offer that as the next step.
 *
 * Plausible, ❗ never proven: both codes also come back for an item that is genuinely
 * locked down, or on a volume that really has no Trash. So the offer is ADDITIVE, an
 * extra line under whatever the OS actually said, never a replacement for it.
 *
 * Lives here rather than beside the Rust enum because this is the only question anyone
 * asks of the value; splitting the vocabulary from the judgement keeps one rule in one
 * place. `trash-refused-messages.test.ts` walks every variant, so a new one can't
 * silently default into the offer.
 */
export function mayBeAPermissionGrantAway(reason: TrashRefusalKind): boolean {
  return reason === 'notPermitted' || reason === 'noTrashForVolume'
}

/** Each reason a trash was refused for, with its count, the strongest first. */
export function trashRefusedReasons(refused: {
  reason: TrashRefusalKind
  itemCount: number
  byReason?: TrashRefusedReason[]
}): TrashRefusedReason[] {
  const { reason, itemCount, byReason } = refused
  return byReason !== undefined && byReason.length > 0 ? byReason : [{ reason, itemCount }]
}

/**
 * The sentence naming how many items the OS turned down for one reason.
 *
 * Two surfaces share it: the error dialog for a batch where NOTHING went, and
 * the toast beside a batch that took some items and had to leave the rest
 * (`composeTrashRefusedToast`). One wording for one fact, so the partial ending
 * can't drift from the total one.
 */
export function trashRefusedCountSentence(reason: TrashRefusalKind, itemCount: number): string {
  return w(`trashRefused.message.${reason}`, { count: itemCount })
}

/** A refused trash's advice; the five reasons that offer deleting permanently name its live key. */
function trashRefusedSuggestion(reason: TrashRefusalKind): string {
  if (
    reason !== 'trashNotWritable' &&
    reason !== 'noTrashForVolume' &&
    reason !== 'pastBinLimit' &&
    reason !== 'nameNotRecyclable' &&
    reason !== 'cloudDriveRefused'
  ) {
    return w(`trashRefused.suggestion.${reason}`)
  }
  const deletePermanentlyKey = liveShortcut('file.deletePermanently')
  return deletePermanentlyKey === undefined
    ? w(`trashRefused.suggestion.${reason}WithoutKey`)
    : w(`trashRefused.suggestion.${reason}WithKey`, { deletePermanentlyKey })
}

/**
 * A refused trash, worded from the reason the OS gave rather than from its sentence.
 *
 * ❗ It never says "try again" for a permission-shaped refusal. Retrying cannot change
 * one, and a real report came back describing exactly that advice, under a folded
 * "Technical details" that held the only useful part.
 */
export function trashRefusedMessage(
  error: Extract<WriteOperationError, { type: 'trash_refused' }>,
): FriendlyErrorMessage {
  const reasons = trashRefusedReasons(error)
  const [strongest, ...others] = reasons.map(({ reason, itemCount }) => ({
    kept: trashRefusedCountSentence(reason, itemCount),
    advice: trashRefusedSuggestion(reason),
  }))
  // Several reasons in one batch: each keeps its own advice right behind it, since "close
  // them" and "raise the limit" are about different items. The strongest one's comes last, in
  // the dialog's own place for advice.
  const message = joinSentences([...others.flatMap(({ kept, advice }) => [kept, advice]), strongest.kept])
  const suggestion = strongest.advice
  // ❗ `onlineOnly` overrides the reason. An evicted cloud file refuses as 513
  // (`notPermitted`) as readily as 3328 (`noTrashForVolume`), so the reason can't
  // tell the two apart, and sending someone to System Settings to grant Full Disk
  // Access when their real problem is a file that lives on Dropbox's servers is a
  // wrong answer they'd act on. The backend reads the flag at the refusal
  // (`delete/cloud_trash.rs`).
  const offerGrant =
    hasCapability('fullDiskAccess') && fdaIsMissing() && !error.onlineOnly && mayBeAPermissionGrantAway(error.reason)
  return {
    title: w('trashRefused.title'),
    message,
    suggestion: offerGrant ? `${suggestion} ${w('trashRefused.suggestion.noFullDiskAccess')}` : suggestion,
  }
}
