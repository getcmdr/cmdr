/**
 * Pins how a failed viewer open is logged and what it shows. An ERROR log counts toward an
 * auto-sent error report, so it's for failures that are ours to fix. An environmental
 * outcome the window already renders with a way forward (a timeout, a file that's gone) logs
 * at warn: at error level those filed reports of their own (ERR-GW3BE, ERR-XV6SN).
 */

import { describe, expect, it, vi } from 'vitest'

import { handleMediaLoadFailure, handleOpenFailure } from './viewer-open-failure'
import { tString } from '#lib/intl/messages.svelte.js'
import type { Logger } from '#lib/logging/logger.js'
import type { ViewerError } from '#lib/ipc/bindings.js'

function fakeLog() {
  const log = { trace: vi.fn(), debug: vi.fn(), info: vi.fn(), warn: vi.fn(), error: vi.fn() }
  return { log, asLogger: log as unknown as Logger }
}

/** The shape `viewerOpen` throws: an `Error` carrying the typed `ViewerError`. */
function viewerFailure(viewerError: ViewerError): Error {
  return Object.assign(new Error(viewerError.kind), { viewerError })
}

describe('handleOpenFailure log level', () => {
  // What the world did to the open, and the window says so.
  const environmental: ViewerError[] = [
    { kind: 'timedOut' },
    { kind: 'stoppedResponding' },
    { kind: 'notFound', path: '/gone.txt' },
    { kind: 'isDirectory' },
    { kind: 'linkTargetUnreachable' },
    { kind: 'linkNeedsConsent' },
    { kind: 'tooLargeToPreview', size: 2_000_000_000, cap: 1_000_000_000 },
    { kind: 'archive', failure: 'unreadable', message: 'damaged entry' },
    { kind: 'needsPassword', container: 'archive', wrongAttempt: false },
    { kind: 'cancelled' },
    { kind: 'io', message: 'Input/output error (os error 5)' },
    { kind: 'permissionDenied', refusal: 'filePermissions' },
    { kind: 'deviceDisconnected' },
    { kind: 'directConnectionOff' },
    // cmdr-reports#110: a file someone has open on a share.
    { kind: 'fileInUse' },
  ]
  // Can't happen on an open unless our own code is wrong.
  const defects: ViewerError[] = [
    { kind: 'sessionNotFound', sessionId: 'sess-1' },
    { kind: 'outOfRange' },
    { kind: 'destinationIsReadOnly' },
  ]

  it.each(environmental.map((e) => [e.kind, e] as const))('logs %s at warn', (_kind, viewerError) => {
    const { log, asLogger } = fakeLog()

    handleOpenFailure(asLogger, 'Open', viewerFailure(viewerError))

    expect(log.error).not.toHaveBeenCalled()
    expect(log.warn).toHaveBeenCalledTimes(1)
  })

  it.each(defects.map((e) => [e.kind, e] as const))('keeps %s at error, since it is a defect', (_kind, viewerError) => {
    const { log, asLogger } = fakeLog()

    handleOpenFailure(asLogger, 'Open', viewerFailure(viewerError))

    expect(log.error).toHaveBeenCalledTimes(1)
    expect(log.warn).not.toHaveBeenCalled()
  })

  it('keeps a failure that never reached the typed path at error, since that one is a defect', () => {
    const { log, asLogger } = fakeLog()

    const failure = handleOpenFailure(asLogger, 'Open', new TypeError('undefined is not an object'))

    expect(failure).toEqual({ message: tString('viewer.error.readFailed'), canRetry: true })
    expect(log.error).toHaveBeenCalledTimes(1)
    expect(log.warn).not.toHaveBeenCalled()
  })
})

describe('handleOpenFailure copy', () => {
  function copyFor(viewerError: ViewerError) {
    return handleOpenFailure(fakeLog().asLogger, 'Open', viewerFailure(viewerError))
  }

  it('offers Retry for a timed-out open', () => {
    expect(copyFor({ kind: 'timedOut' })).toEqual({ message: tString('viewer.error.timeout'), canRetry: true })
  })

  it('says a file that is gone was moved or deleted, not that reading it went wrong', () => {
    expect(copyFor({ kind: 'notFound', path: '/gone.txt' })).toEqual({
      message: tString('viewer.error.notFound'),
      canRetry: false,
    })
  })

  it('says a folder has nothing to view', () => {
    expect(copyFor({ kind: 'isDirectory' })).toEqual({ message: tString('viewer.error.isDirectory'), canRetry: false })
  })

  // A double-click on an encrypted zip entry used to land on the generic archive copy, with no way in.
  it.each([false, true])('asks for an archive password (wrong attempt: %s) and offers Retry', (wrongAttempt) => {
    expect(copyFor({ kind: 'needsPassword', container: 'archive', wrongAttempt })).toEqual({
      message: tString('errors.volume.needsPassword'),
      canRetry: true,
      unlock: { container: 'archive', wrongAttempt },
    })
  })

  it('words a locked backup as a backup', () => {
    expect(copyFor({ kind: 'needsPassword', container: 'resticRepo', wrongAttempt: false })).toEqual({
      message: tString('errors.volume.backupNeedsPassword'),
      canRetry: true,
      unlock: { container: 'resticRepo', wrongAttempt: false },
    })
  })

  it('keeps a damaged archive on the generic archive copy, with no prompt', () => {
    expect(copyFor({ kind: 'archive', failure: 'unreadable', message: 'bad crc' })).toEqual({
      message: tString('viewer.error.archiveUnreadable'),
      canRetry: false,
    })
  })

  // #2239: it read as a kind of archive Cmdr doesn't know, or a damaged one.
  it('says an archive is too large, with no Retry', () => {
    expect(copyFor({ kind: 'archive', failure: 'tooLarge', message: 'too many items' })).toEqual({
      message:
        'This file is in an archive that’s too large for Cmdr to read. The archive itself may be fine: try opening it with another app.',
      canRetry: false,
    })
  })

  // #2314: it read as a damaged archive.
  it('says a link in an archive is a link, with no Retry', () => {
    expect(copyFor({ kind: 'archive', failure: 'link', message: 'no bytes' })).toEqual({
      message: 'This is a link, so there’s nothing in it to show. Open what it points to instead.',
      canRetry: false,
    })
  })

  // cmdr-reports#110: an SMB sharing violation read as "Couldn't read this file".
  it('says a file in use is open somewhere else, and offers Retry for once it is closed', () => {
    expect(copyFor({ kind: 'fileInUse' })).toEqual({ message: tString('errors.volume.fileInUse'), canRetry: true })
  })

  // A Retry can't grant access, so a refusal offers none and names who can.
  it.each([
    ['filePermissions', 'viewer.error.permissionDenied.filePermissions'],
    ['server', 'viewer.error.permissionDenied.server'],
    ['phone', 'viewer.error.permissionDenied.phone'],
  ] as const)('says who can grant access for a %s refusal, with no Retry', (refusal, key) => {
    expect(copyFor({ kind: 'permissionDenied', refusal })).toEqual({ message: tString(key), canRetry: false })
  })

  it('points a macOS privacy refusal at Full Disk Access, in the pane names the Mac shows', () => {
    const failure = copyFor({ kind: 'permissionDenied', refusal: 'systemPrivacy' })

    expect(failure.canRetry).toBe(false)
    expect(failure.message).toBe(
      tString('viewer.error.permissionDenied.systemPrivacy', {
        systemSettings: 'System Settings',
        privacyAndSecurity: 'Privacy & Security',
        fullDiskAccess: 'Full Disk Access',
      }),
    )
    expect(failure.message).toContain('Full Disk Access')
  })

  it('says a share or drive that went away can be retried once it is back', () => {
    expect(copyFor({ kind: 'deviceDisconnected' })).toEqual({
      message: tString('viewer.error.deviceDisconnected'),
      canRetry: true,
    })
  })
})

// getcmdr/cmdr#1138: a picture or PDF on a volume that stops arriving partway says why, with the
// open's own message and Retry rule, where it used to say "stopped responding" whatever the cause.
describe('handleMediaLoadFailure', () => {
  it.each([
    [{ kind: 'fileInUse' }, 'errors.volume.fileInUse', true],
    [{ kind: 'stoppedResponding' }, 'viewer.error.stoppedResponding', true],
    [{ kind: 'linkTargetUnreachable' }, 'viewer.error.linkTargetUnreachable', true],
    [{ kind: 'linkNeedsConsent' }, 'viewer.error.linkNeedsConsent', false],
    [{ kind: 'notFound', path: '/gone.png' }, 'viewer.error.notFound', false],
    [{ kind: 'permissionDenied', refusal: 'server' }, 'viewer.error.permissionDenied.server', false],
    [{ kind: 'deviceDisconnected' }, 'viewer.error.deviceDisconnected', true],
    [{ kind: 'directConnectionOff' }, 'viewer.error.directConnectionOff', true],
    [{ kind: 'io', message: 'Input/output error' }, 'viewer.error.readFailed', true],
  ] as const)('shows %o as the open would', (failure, key, canRetry) => {
    const { log, asLogger } = fakeLog()

    expect(handleMediaLoadFailure(asLogger, failure)).toEqual({ message: tString(key), canRetry })
    expect(log.warn).toHaveBeenCalledTimes(1)
    expect(log.error).not.toHaveBeenCalled()
  })

  it('logs a failed load with no reason at error, since the backend always gives one', () => {
    const { log, asLogger } = fakeLog()

    expect(handleMediaLoadFailure(asLogger, null)).toEqual({
      message: tString('viewer.error.readFailed'),
      canRetry: true,
    })
    expect(log.error).toHaveBeenCalledTimes(1)
  })
})
