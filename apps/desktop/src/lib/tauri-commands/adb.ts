// Android devices over ADB: the device list and connecting one as a volume.
// Contract: `docs/specs/android-adb-backend.md` § "App wiring".

import { commands, type AdbConnectOutcomeError } from '#lib/ipc/bindings.js'
import { TypedFailure } from '#lib/ipc/typed-failure.js'
import { forwardIpc, unwrapIpc } from './ipc-types'

export type { AdbConnectOutcomeError, AdbInstallStatus } from '#lib/ipc/bindings.js'

/** A connect refusal, still carrying the backend's typed reason. */
export class AdbConnectFailure extends TypedFailure<AdbConnectOutcomeError> {
  constructor(failure: AdbConnectOutcomeError) {
    super(failure, `adb connect refused: ${failure.type}`)
    this.name = 'AdbConnectFailure'
  }
}

/** The typed refusal behind a caught value, or `null` when it isn't one. */
export function asAdbConnectError(error: unknown): AdbConnectOutcomeError | null {
  return error instanceof AdbConnectFailure ? error.failure : null
}

/** `binaryPath` is `null` for "look for `adb` the usual way". */
export const setAdbSettings = forwardIpc(() => commands.setAdbSettings)

/**
 * A name for one connect attempt, minted BEFORE the dial so a Cancel button is
 * armed while the phone is still showing its "Allow USB debugging?" prompt.
 * {@link cancelAdbConnect} takes the same one.
 *
 * ❗ Its own prefix, ❌ never `newServerAttemptId`'s: ADB files attempts in its
 * own table (`adb/volume_wiring.rs`), so an id shaped like a server's would be
 * cancelled against the wrong one and answer a silent `false`.
 */
export function newAdbAttemptId(): string {
  return `adb-connect-${crypto.randomUUID()}`
}

/**
 * Connects a device and registers it as a volume (`attemptId` from `newAdbAttemptId`).
 * Throws {@link AdbConnectFailure} on refusal.
 */
export const connectAdbDevice = unwrapIpc(
  () => commands.connectAdbDevice,
  (err) => {
    throw new AdbConnectFailure(err)
  },
)

export const cancelAdbConnect = forwardIpc(() => commands.cancelAdbConnect)

export const getAdbInstallStatus = forwardIpc(() => commands.getAdbInstallStatus)

/**
 * ❗ One call per click. This is the only path allowed to retry `adb
 * start-server`, so ❌ never poll it or call it on mount.
 */
export const recheckAdbInstall = forwardIpc(() => commands.recheckAdbInstall)
