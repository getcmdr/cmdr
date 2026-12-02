// One command family for "a server", whatever protocol it speaks: the saved
// list, the two dials, cancel, disconnect, the pin, and the two forgets.
//
// ❗ The frontend branches on protocol NOWHERE above this line. The per-protocol
// commands (`./sftp`, `./webdav`) stay for what only that protocol has (host
// keys, key files, a WebDAV URL); everything the Servers list, the switcher, and the
// sign-in sheet do goes through here.
//
// What each outcome means and which side owns it:
// `src-tauri/src/commands/DETAILS.md` § `servers.rs`, over
// `src-tauri/src/commands/servers.rs`.

import { commands } from '#lib/ipc/bindings.js'
import type { SavedPlaceRefusal, SecretOffer, ServerConnectOutcome, ServerTarget } from '#lib/ipc/bindings.js'
import { TypedFailure, failureOf } from '#lib/ipc/typed-failure.js'
import { throwKeychainError } from '#lib/servers/keychain-failure.js'
import type { NetworkHost } from '#lib/file-explorer/types.js'
import { forwardIpc, unwrapIpc } from './ipc-types'

export type {
  EjectAndSaveOutcome,
  SavedPlace,
  SavedPlaceRefusal,
  SavedServer,
  SecretOffer,
  ServerConnectOutcome,
  ServerProtocol,
  ServerTarget,
} from '#lib/ipc/bindings.js'

/**
 * An `Error` that still carries `connect_saved_place`'s typed refusal.
 *
 * ❗ Both refusals mean the row the dial was picked from went stale:
 * `volumes-changed` is debounced, so another pane's dial or a forget can land in
 * between. Each caller maps them to a MOVE (reload, close), ❌ never a sentence.
 */
export class SavedPlaceFailure extends TypedFailure<SavedPlaceRefusal> {
  constructor(failure: SavedPlaceRefusal) {
    super(failure, `saved place refused: ${failure.reason} (${failure.volumeId})`)
    this.name = 'SavedPlaceFailure'
  }
}

/** The typed refusal behind a caught value, or `null` when it isn't one. */
export function asSavedPlaceRefusal(error: unknown): SavedPlaceRefusal | null {
  return failureOf(SavedPlaceFailure, error)
}

export const listSavedServers = forwardIpc(() => commands.listSavedServers)

export const savedServerOfShareList = forwardIpc(() => commands.savedServerOfShareList)

/**
 * The host the share list at `path` signs in to, as its listing resolves it (so by the id
 * the share cache and the session credential are keyed by), or `null`. Cached state only.
 */
export async function shareListHost(path: string): Promise<NetworkHost | null> {
  const host = await commands.shareListHost(path)
  if (!host) return null
  const { hostname, ipAddress, ...rest } = host
  return { ...rest, hostname: hostname ?? undefined, ipAddress: ipAddress ?? undefined }
}

/**
 * A name for one connect attempt, minted BEFORE the dial so a cancel button is
 * armed from the first millisecond. `cancelServerConnect` takes the same one.
 */
export function newServerAttemptId(): string {
  return `server-connect-${crypto.randomUUID()}`
}

/**
 * Dials a server the user already saved, by its place's volume id.
 *
 * ❗ Only for a place with NO registered volume. A registered volume that dropped
 * is mended by `reconnectVolumeWithCredentials`, and re-dialing it would register
 * a second volume. `servers/connect-flow.ts` is what picks between them; a stale
 * pick throws a {@link SavedPlaceFailure}, which a user should never see.
 *
 * `username` is the sheet's account field, which only an SMB share's sheet has;
 * SFTP, WebDAV, and S3 ignore it.
 */
export async function connectSavedPlace(
  volumeId: string,
  attemptId: string,
  secret: SecretOffer | null = null,
  username: string | null = null,
): Promise<ServerConnectOutcome> {
  const result = await commands.connectSavedPlace(volumeId, attemptId, secret, username)
  if (result.status === 'error') throw new SavedPlaceFailure(result.error)
  return result.data
}

/**
 * Dials a server the user just typed, in add mode. A successful dial registers
 * the volume AND saves the server, so its second use costs one keystroke.
 */
export async function connectServer(
  target: ServerTarget,
  attemptId: string,
  secret: SecretOffer | null = null,
): Promise<ServerConnectOutcome> {
  return await commands.connectServer(target, attemptId, secret)
}

export const cancelServerConnect = forwardIpc(() => commands.cancelServerConnect)

export const disconnectPlace = forwardIpc(() => commands.disconnectPlace)

export const setPlacePinned = forwardIpc(() => commands.setPlacePinned)

export const setPlaceAutoReconnect = forwardIpc(() => commands.setPlaceAutoReconnect)

export const forgetServer = forwardIpc(() => commands.forgetServer)

export const hasServerSecret = forwardIpc(() => commands.hasServerSecret)

export const forgetServerSecret = forwardIpc(() => commands.forgetServerSecret)

/**
 * Saves an edited server (`editing` is the saved place id, `null` for "Add anyway").
 * The backend decides whether an address change moves the server, secret, and favorites.
 */
export const updateSavedServer = forwardIpc(() => commands.updateSavedServer)

export const savedServerId = forwardIpc(() => commands.savedServerId)

/** ❗ Pass the row `id`, never an address. */
export const forgetSavedSmbHost = forwardIpc(() => commands.forgetSavedSmbHost)

/** ❗ Call BEFORE `forgetSavedSmbHost`, which removes the rows its names come from. */
export const forgetSavedSmbHostPassword = unwrapIpc(() => commands.forgetSavedSmbHostPassword, throwKeychainError)

export const updateSavedSmbHost = forwardIpc(() => commands.updateSavedSmbHost)

export const ejectAndUpdateSavedSmbHost = forwardIpc(() => commands.ejectAndUpdateSavedSmbHost)

export const updateSavedS3Account = forwardIpc(() => commands.updateSavedS3Account)

export const saveS3AccountRoot = forwardIpc(() => commands.saveS3AccountRoot)
