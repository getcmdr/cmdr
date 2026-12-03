/**
 * What a compare open that didn't succeed shows and logs. A side's own failure reads as the
 * viewer's copy for that failure, prefixed with which side it was (`viewer-open-failure.ts`);
 * the compare-wide ones (too big for text, a stalled pull, a timeout) have their own wording.
 */

import { asCompareError, type CompareError, type CompareSide } from '#lib/tauri-commands/index.js'
import { tString } from '#lib/intl/messages.svelte.js'
import type { Logger } from '#lib/logging/logger.js'
import { logLevelFor, viewerErrorCopy } from '../viewer/viewer-open-failure'

export interface CompareOpenFailure {
  message: string
  /** Retry applies: the same open may well work next time. */
  canRetry: boolean
  /** The files are too big for the text diff: offer the byte compare. */
  offersBytes: boolean
  /** The window is going away on purpose (a cancel): show nothing. */
  silent: boolean
}

function sideMessage(side: CompareSide, message: string): string {
  return side === 'left'
    ? tString('compare.open.leftFile', { message })
    : tString('compare.open.rightFile', { message })
}

function failure(message: string, canRetry: boolean): CompareOpenFailure {
  return { message, canRetry, offersBytes: false, silent: false }
}

function copyFor(error: CompareError | null): CompareOpenFailure {
  if (!error) return failure(tString('compare.open.generic'), true)
  switch (error.kind) {
    case 'side': {
      const ve = error.error
      // A locked archive entry: the unlock prompt lives in the main window's panes.
      if (ve.kind === 'needsPassword') {
        return failure(sideMessage(error.side, tString('compare.open.needsPassword')), true)
      }
      const copy = viewerErrorCopy(ve)
      return failure(sideMessage(error.side, copy.message), copy.canRetry)
    }
    case 'tooLargeForText':
      return { ...failure(tString('compare.open.tooLargeForText'), false), offersBytes: true }
    case 'timedOut':
      return failure(tString('viewer.error.timeout'), true)
    case 'stoppedResponding':
      return failure(tString('viewer.error.stoppedResponding'), true)
    case 'cancelled':
      return { ...failure('', false), silent: true }
    case 'sessionNotFound':
      return failure(tString('compare.open.generic'), true)
    default: {
      const unhandled: never = error
      return unhandled
    }
  }
}

/**
 * Whether the world caused the failure (`warn`, rendered with a way forward) or only our own code
 * can (`error`: an error log counts toward an auto-sent error report). Exhaustive on purpose.
 */
function logLevelForCompare(error: CompareError | null): 'warn' | 'error' {
  if (!error) return 'error'
  switch (error.kind) {
    case 'side':
      return logLevelFor(error.error)
    case 'tooLargeForText':
    case 'timedOut':
    case 'stoppedResponding':
    case 'cancelled':
      return 'warn'
    case 'sessionNotFound':
      return 'error'
    default: {
      const unhandled: never = error
      return unhandled
    }
  }
}

/** Logs a failed open (`action` names which site) and returns what the window shows for it. */
export function handleCompareOpenFailure(log: Logger, action: string, e: unknown): CompareOpenFailure {
  const error = asCompareError(e)
  if (logLevelForCompare(error) === 'warn') {
    log.warn('{action} failed: {error}', { action, error: String(e) })
  } else {
    log.error('{action} failed: {error}', { action, error: String(e) })
  }
  return copyFor(error)
}
