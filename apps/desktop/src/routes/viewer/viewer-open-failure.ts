/**
 * What an open that didn't succeed shows and logs. The viewer's three open sites (mount,
 * Retry, and the view-as-text / view-as-media reopen) all go through `handleOpenFailure`,
 * and a picture or PDF on a volume that stops arriving after the open goes through
 * `handleMediaLoadFailure`, so they all render one consistent, per-variant message.
 */

import { asViewerError, type ViewerError } from '#lib/tauri-commands/index.js'
import type { LockedContainer, ReadRefusal } from '#lib/ipc/bindings.js'
import { tString } from '#lib/intl/messages.svelte.js'
import { systemStrings } from '#lib/system-strings.svelte.js'
import type { Logger } from '#lib/logging/logger.js'

/** A locked container the open met: the window raises the unlock prompt for it. */
export interface UnlockRequest {
  container: LockedContainer
  wrongAttempt: boolean
}

export interface OpenFailure {
  message: string
  canRetry: boolean
  /** Set when a password would open it: the page prompts, and `message` stays behind if the person cancels. */
  unlock?: UnlockRequest
}

/**
 * Maps a typed viewer error to the display copy + whether Retry applies. Exported for the
 * compare window, which words each side's open failure with the viewer's own copy.
 */
export function viewerErrorCopy(ve: ViewerError): OpenFailure {
  if (ve.kind === 'timedOut') return { message: tString('viewer.error.timeout'), canRetry: true }
  if (ve.kind === 'stoppedResponding') {
    return { message: tString('viewer.error.stoppedResponding'), canRetry: true }
  }
  if (ve.kind === 'notFound') return { message: tString('viewer.error.notFound'), canRetry: false }
  if (ve.kind === 'isDirectory') return { message: tString('viewer.error.isDirectory'), canRetry: false }
  if (ve.kind === 'tooLargeToPreview') return { message: tString('viewer.error.tooLargeToPreview'), canRetry: false }
  if (ve.kind === 'archive') return archiveFailure(ve)
  if (ve.kind === 'needsPassword') return needsPasswordFailure(ve)
  if (ve.kind === 'coldStorage') return { message: tString('viewer.error.coldStorage'), canRetry: false }
  // Open somewhere else: once it's closed there, the same open is the way out (cmdr-reports#110).
  if (ve.kind === 'fileInUse') return { message: tString('errors.volume.fileInUse'), canRetry: true }
  if (ve.kind === 'linkNeedsConsent') {
    return { message: tString('viewer.error.linkNeedsConsent'), canRetry: false }
  }
  if (ve.kind === 'linkTargetUnreachable') {
    return { message: tString('viewer.error.linkTargetUnreachable'), canRetry: true }
  }
  // A Retry can't grant access, so the message says who can instead.
  if (ve.kind === 'permissionDenied') return { message: permissionDeniedMessage(ve.refusal), canRetry: false }
  // The share or drive comes back (Cmdr reconnects a share on its own), and then the same open works.
  if (ve.kind === 'deviceDisconnected') {
    return { message: tString('viewer.error.deviceDisconnected'), canRetry: true }
  }
  // Opened again, the file reads through whatever serves the share now.
  if (ve.kind === 'directConnectionOff') {
    return { message: tString('viewer.error.directConnectionOff'), canRetry: true }
  }
  return { message: tString('viewer.error.readFailed'), canRetry: true }
}

function archiveFailure(ve: Extract<ViewerError, { kind: 'archive' }>): OpenFailure {
  // An archive that's too large may be fine, so it never reads as damaged.
  // A link in an archive has nothing to show, and the archive is fine.
  if (ve.failure === 'link') return { message: tString('viewer.error.archiveLink'), canRetry: false }
  const key = ve.failure === 'tooLarge' ? 'viewer.error.archiveTooLarge' : 'viewer.error.archiveUnreadable'
  return { message: tString(key), canRetry: false }
}

/**
 * Maps a caught viewer-open failure to the display copy + whether Retry applies. Every
 * branch reads the typed `ViewerError`; anything that never reached the typed path at all
 * reads as the generic copy rather than as the backend's own English.
 */
function openFailureCopy(ve: ViewerError | null): OpenFailure {
  return ve ? viewerErrorCopy(ve) : { message: tString('viewer.error.readFailed'), canRetry: true }
}

/** A password opens it: the page prompts, and Retry after a cancel re-runs the open, which prompts again. */
function needsPasswordFailure(ve: Extract<ViewerError, { kind: 'needsPassword' }>): OpenFailure {
  return {
    message: tString(
      ve.container === 'resticRepo' ? 'errors.volume.backupNeedsPassword' : 'errors.volume.needsPassword',
    ),
    canRetry: true,
    unlock: { container: ve.container, wrongAttempt: ve.wrongAttempt },
  }
}

/** Who can lift a read refusal, as the backend decided it (`ReadRefusal`): ❌ never re-derived here. */
function permissionDeniedMessage(refusal: ReadRefusal): string {
  switch (refusal) {
    case 'systemPrivacy':
      return tString('viewer.error.permissionDenied.systemPrivacy', {
        systemSettings: systemStrings.systemSettings,
        privacyAndSecurity: systemStrings.privacyAndSecurity,
        fullDiskAccess: systemStrings.fullDiskAccess,
      })
    case 'filePermissions':
      return tString('viewer.error.permissionDenied.filePermissions')
    case 'server':
      return tString('viewer.error.permissionDenied.server')
    case 'phone':
      return tString('viewer.error.permissionDenied.phone')
    default: {
      const unhandled: never = refusal
      return unhandled
    }
  }
}

/**
 * Whether a typed failure is the world's doing, which the window renders with a way forward
 * (`warn`), or can't reach an open unless our own code is wrong (`error`). An error log counts
 * toward an auto-sent error report, so only the second kind files one. Exhaustive on purpose:
 * a new `ViewerError` variant doesn't compile here until someone decides which it is.
 *
 * `cancelled` means the window closed mid-pull or the read was stopped on purpose; `io` is
 * what the OS or the source refused (permission denied, a disk read error, a phone or a
 * repository that dropped mid-read). The error side can't reach an open at all: no live
 * session, a line past the end, a save-only refusal. The session ops (reload, tail mode,
 * encoding) log by the same rule: `viewer-session-op-failure.ts`.
 */
// eslint-disable-next-line complexity -- one exhaustive switch, a case per variant, which is its point
export function logLevelFor(ve: ViewerError): 'warn' | 'error' {
  switch (ve.kind) {
    case 'timedOut':
    case 'stoppedResponding':
    case 'notFound':
    case 'isDirectory':
    case 'tooLargeToPreview':
    case 'archive':
    case 'needsPassword':
    case 'coldStorage':
    case 'fileInUse':
    case 'linkTargetUnreachable':
    case 'linkNeedsConsent':
    case 'permissionDenied':
    case 'deviceDisconnected':
    case 'directConnectionOff':
    case 'notEnoughSpace': // only an "Open with" pull checks for room, so a viewer open never meets it
    case 'cancelled':
    case 'io':
      return 'warn'
    case 'sessionNotFound':
    case 'outOfRange':
    case 'destinationIsReadOnly':
      return 'error'
    default: {
      const unhandled: never = ve
      return unhandled
    }
  }
}

/**
 * Logs a failed open (`action` names which site) and returns what the window shows for it.
 * A failure that never reached the typed path at all logs at error too: that one is a defect.
 */
export function handleOpenFailure(log: Logger, action: string, e: unknown): OpenFailure {
  return reportFailure(log, action, asViewerError(e), String(e))
}

/**
 * Logs a picture's or PDF's load from a volume that stopped partway (`viewer-media-load`'s
 * `failed`) and returns what the window shows: the typed `failure` reads exactly as the same
 * refusal at open does. A `failed` with no reason never comes from the backend, so it logs at
 * error like any untyped open failure.
 */
export function handleMediaLoadFailure(log: Logger, failure: ViewerError | null): OpenFailure {
  return reportFailure(log, 'Media load', failure, failure ? JSON.stringify(failure) : 'no reason given')
}

function reportFailure(log: Logger, action: string, ve: ViewerError | null, error: string): OpenFailure {
  if (ve && logLevelFor(ve) === 'warn') {
    log.warn('{action} failed: {error}', { action, error })
  } else {
    log.error('{action} failed: {error}', { action, error })
  }
  return openFailureCopy(ve)
}
