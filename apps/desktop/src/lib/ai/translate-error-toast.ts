/**
 * Maps a typed AI-translation failure to a friendly, actionable toast.
 *
 * Both the Search and Selection dialogs translate a natural-language prompt through the
 * backend (`translate_search_query` / `translate_selection_query`). When that call fails,
 * the backend returns a typed `AiTranslateError { kind, message }` (see
 * `src-tauri/src/ai/translate_error.rs`). The dialogs surface it through QueryDialog so the
 * user learns WHY nothing came back instead of staring at a silent no-op.
 *
 * We branch on `kind`, never on the message string (the `no-error-string-match` rule). Keep
 * the switch below in lockstep with the `AiTranslateErrorKind` enum on the Rust side.
 */

import type { AiTranslateErrorKind, ManagedAiRefusal } from '#lib/ipc/bindings.js'
import { managedAiRefusalMessage } from '#lib/managed-policy/ai-refusal.js'
import { addToast, type ToastLevel } from '#lib/ui/toast/toast-store.svelte.js'
import { nextStepToast, retireNextStepToast } from '#lib/ui/toast/next-step-toast.js'
import { tString } from '#lib/intl/messages.svelte.js'
import CloudAiOffToastContent from './CloudAiOffToastContent.svelte'

/** A thrown AI-translation failure: a real `Error` that also carries the typed `kind`. */
export type AiTranslateThrown = Error & { kind: AiTranslateErrorKind; managed?: ManagedAiRefusal | null }

const ALL_KINDS: ReadonlySet<string> = new Set<AiTranslateErrorKind>([
  'off',
  'noCloudConsent',
  'notConfigured',
  'authFailed',
  'rateLimited',
  'timeout',
  'unavailable',
  'emptyResponse',
  'serverError',
  'parseError',
  'unknownProvider',
  'managed',
  'stopped',
])

/**
 * True when `e` is an AI-translation failure carrying a known `kind`. The IPC wrapper throws
 * `Object.assign(new Error(message), { kind, message })`, so the kind rides on the Error.
 */
export function isAiTranslateError(e: unknown): e is AiTranslateThrown {
  return (
    e instanceof Error &&
    'kind' in e &&
    typeof (e as { kind: unknown }).kind === 'string' &&
    ALL_KINDS.has((e as { kind: string }).kind)
  )
}

/**
 * True when cloud AI was turned off while the translation was out. The person did that themselves, so
 * there's nothing to tell them: the caller puts its box back as it was.
 */
export function isAiTranslateStopped(e: unknown): boolean {
  return isAiTranslateError(e) && e.kind === 'stopped'
}

export interface AiTranslateToastCopy {
  title: string
  /** Second line: the suggested next step. */
  body: string
  level: ToastLevel
  /** The body names something to do besides asking again, so the toast stays up longer. */
  namesNextStep: boolean
}

/**
 * Friendly, actionable copy for each failure kind. Pure, so it's unit-tested directly.
 * Follows the style guide: no "error"/"failed" in the user-facing strings, active voice,
 * sentence case, one concrete next step. `managed` is the rule a `managed` failure carries
 * (`err.managed`); the body names it, and stays generic when it's absent. `stopped` has no copy:
 * nobody hears about it.
 */
export function aiTranslateErrorToast(
  kind: Exclude<AiTranslateErrorKind, 'stopped'>,
  managed?: ManagedAiRefusal | null,
): AiTranslateToastCopy {
  switch (kind) {
    case 'off':
      return {
        title: tString('ai.translateError.off.title'),
        body: tString('ai.translateError.off.body'),
        level: 'warn',
        namesNextStep: true,
      }
    case 'noCloudConsent':
      return {
        title: tString('ai.translateError.noCloudConsent.title'),
        body: tString('ai.translateError.noCloudConsent.body'),
        level: 'warn',
        namesNextStep: true,
      }
    case 'notConfigured':
      return {
        title: tString('ai.translateError.notConfigured.title'),
        body: tString('ai.translateError.notConfigured.body'),
        level: 'warn',
        namesNextStep: true,
      }
    case 'authFailed':
      return {
        title: tString('ai.translateError.authFailed.title'),
        body: tString('ai.translateError.authFailed.body'),
        level: 'error',
        namesNextStep: true,
      }
    case 'rateLimited':
      return {
        title: tString('ai.translateError.rateLimited.title'),
        body: tString('ai.translateError.rateLimited.body'),
        level: 'warn',
        namesNextStep: true,
      }
    case 'timeout':
      return {
        title: tString('ai.translateError.timeout.title'),
        body: tString('ai.translateError.timeout.body'),
        level: 'warn',
        namesNextStep: false,
      }
    case 'unavailable':
      return {
        title: tString('ai.translateError.unavailable.title'),
        body: tString('ai.translateError.unavailable.body'),
        level: 'warn',
        namesNextStep: true,
      }
    case 'emptyResponse':
      return {
        title: tString('ai.translateError.emptyResponse.title'),
        body: tString('ai.translateError.emptyResponse.body'),
        level: 'warn',
        namesNextStep: true,
      }
    case 'serverError':
      return {
        title: tString('ai.translateError.serverError.title'),
        body: tString('ai.translateError.serverError.body'),
        level: 'warn',
        namesNextStep: false,
      }
    case 'parseError':
      return {
        title: tString('ai.translateError.parseError.title'),
        body: tString('ai.translateError.parseError.body'),
        level: 'warn',
        namesNextStep: true,
      }
    case 'unknownProvider':
      return {
        title: tString('ai.translateError.unknownProvider.title'),
        body: tString('ai.translateError.unknownProvider.body'),
        level: 'warn',
        namesNextStep: true,
      }
    case 'managed':
      return {
        title: tString('ai.translateError.managed.title'),
        body: managed ? managedAiRefusalMessage(managed) : tString('ai.translateError.managed.body'),
        level: 'info',
        namesNextStep: false,
      }
  }
}

/** Stable id so repeated failures replace the toast in place instead of stacking. */
const AI_TRANSLATE_TOAST_ID = 'ai-translate-error'

/**
 * Surfaces an AI-translation failure as a toast. Returns `true` when `err` was a typed
 * translation failure we recognized and toasted; `false` otherwise (the caller decides
 * whether to show a generic fallback). A `stopped` one counts as handled and shows nothing. Lives here, not inline in QueryDialog, so the mapping
 * stays pure and unit-tested while only this thin wrapper touches `addToast`.
 */
export function showAiTranslateErrorToast(err: unknown): boolean {
  if (!isAiTranslateError(err)) return false
  if (err.kind === 'stopped') return true
  const copy = aiTranslateErrorToast(err.kind, err.managed)
  // "Cloud AI is off" carries a button into the switch (same copy, rendered by the component),
  // since the fix is one click away and a sentence alone would send the user hunting.
  const content = err.kind === 'noCloudConsent' ? CloudAiOffToastContent : `${copy.title}\n${copy.body}`
  addToast(content, {
    level: copy.level,
    dismissal: 'transient',
    ...(copy.namesNextStep ? nextStepToast(AI_TRANSLATE_TOAST_ID) : { id: AI_TRANSLATE_TOAST_ID, timeoutMs: 8000 }),
  })
  return true
}

/** The translation worked, so what the last refusal asked for is done. */
export function retireAiTranslateErrorToast(): void {
  retireNextStepToast(AI_TRANSLATE_TOAST_ID)
}
