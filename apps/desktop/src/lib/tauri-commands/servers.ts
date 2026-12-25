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
import type {
  NfsMountSource,
  SavedPlaceRefusal,
  SecretOffer,
  ServerConnectOutcome,
  ServerTarget,
  SignInWith,
} from '#lib/ipc/bindings.js'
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

/**
 * Every server the user has saved, across all three stores.
 *
 * Cached state only, so calling it on a `volumes-changed` refresh costs no
 * network traffic. An SMB host's places are its saved shares, which carry the
 * pins; the host row never does. See the type's own note.
 */
export const listSavedServers = forwardIpc(() => commands.listSavedServers)

/**
 * The id of the saved server whose Servers row opens the share list at `path`, or `null` (a
 * server nobody saved): what Edit server edits on a share list. Cached state only.
 */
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
 *
 * `ssh` is what the person picked on an SFTP place's sheet, and all that dial offers;
 * `null` walks everything the saved server has.
 */
export async function connectSavedPlace(
  volumeId: string,
  attemptId: string,
  secret: SecretOffer | null = null,
  username: string | null = null,
  ssh: SignInWith | null = null,
): Promise<ServerConnectOutcome> {
  const result = await commands.connectSavedPlace(volumeId, attemptId, secret, username, ssh)
  if (result.status === 'error') throw new SavedPlaceFailure(result.error)
  return result.data
}

/**
 * The saved NFS place an OS-mounted share comes from (its mount table's host and export), or
 * `null` when nothing saved matches. Strict, the backend's call: an IP against a hostname, another
 * port, or another export is no match (`nfs_known_places::saved_place_for_mount`).
 */
export async function savedNfsPlaceForMount(mountedFrom: NfsMountSource): Promise<string | null> {
  return await commands.savedNfsPlaceForMount(mountedFrom)
}

/**
 * Dials a server the user just typed, in add mode. A successful dial registers
 * the volume AND saves the server, so its second use costs one keystroke. `ssh` says a
 * typed secret is an SFTP key file's passphrase.
 */
export async function connectServer(
  target: ServerTarget,
  attemptId: string,
  secret: SecretOffer | null = null,
  ssh: SignInWith | null = null,
): Promise<ServerConnectOutcome> {
  return await commands.connectServer(target, attemptId, secret, ssh)
}

/**
 * Calls off the connect running under `attemptId`, answering whether one was.
 *
 * `false` is what a click landing just after the dial finished looks like, and
 * nothing is wrong with it.
 */
export const cancelServerConnect = forwardIpc(() => commands.cancelServerConnect)

/**
 * Drops a place's session, answering whether there was one.
 *
 * ❗ The place stays SAVED: a pinned place becomes a `saved` row in the switcher.
 * Emits `VolumeUnmounted`, so a pane standing on it goes home.
 */
export const disconnectPlace = forwardIpc(() => commands.disconnectPlace)

/**
 * Moves a place's pin, answering whether a saved place was there.
 *
 * Emits `volumes-changed`: the Network group IS the pinned and connected places,
 * so an unpin the list never hears about leaves a row nothing will remove.
 */
export const setPlacePinned = forwardIpc(() => commands.setPlacePinned)

/**
 * Moves a saved place's "Reconnect automatically" switch, answering whether a
 * saved place was there. Moves the stored switch AND a connected volume's live
 * one, the same two copies the sign-in sheet's save moves, but touches no other
 * field, so a row menu can't clobber a sheet edit. Emits `volumes-changed`.
 */
export const setPlaceAutoReconnect = forwardIpc(() => commands.setPlaceAutoReconnect)

/**
 * Drops a server from the saved list, answering whether one was there.
 *
 * Also drops the session and unregisters the volume, and leaves the stored
 * secret alone: `forgetServerSecret` is the other request.
 */
export const forgetServer = forwardIpc(() => commands.forgetServer)

/**
 * Whether a secret is remembered for the place `id` names.
 *
 * The protocol-agnostic reader behind the "Forget saved password" menu item. A
 * store that didn't answer reads as `false`, the same harmless collapse the
 * per-protocol readers make.
 */
export const hasServerSecret = forwardIpc(() => commands.hasServerSecret)

/** Forgets a place's remembered secret, keeping the SERVER saved. */
export const forgetServerSecret = forwardIpc(() => commands.forgetServerSecret)

/**
 * Saves an edited server, or adds one without connecting.
 *
 * A saved server's PIN isn't in the patch: `setPlacePinned` is the one writer
 * that moves one. A start folder outside the root answers
 * `start_folder_outside_root`, and nothing is written.
 *
 * `editing` is the id of the saved place the edit sheet opened on, `null` for
 * "Add anyway". ❗ The backend decides whether the edit moved the address (and
 * moves the server, its password, and its favorites if so), so a caller never
 * compares addresses itself. Required, so no caller forgets which it is.
 */
export const updateSavedServer = forwardIpc(() => commands.updateSavedServer)

/**
 * The id the servers listing gives the account `server` names, minted by the
 * backend's own id funnel, or `null` for a WebDAV address that isn't a URL.
 * ❗ How to find the row a save made: the stores normalize addresses, so a typed
 * spelling can miss it.
 */
export const savedServerId = forwardIpc(() => commands.savedServerId)

/**
 * Forgets the saved SMB host the listing calls `id`: its manual entry, its
 * sign-in history, and every share saved under it, exactly the rows the listing
 * showed under it. Nothing is unmounted and no password is touched. Answers
 * whether anything was there.
 *
 * ❗ The id alone, never an address: the backend finds the host in the same
 * listing the row came from, so a Forget can't reach a host the row didn't show.
 */
export const forgetSavedSmbHost = forwardIpc(() => commands.forgetSavedSmbHost)

/**
 * Forgets every password stored for the saved SMB host the listing calls `id`
 * (Forget server's "Also forget the saved password"), answering whether one was
 * there. ❗ Call it BEFORE `forgetSavedSmbHost`, which takes away the rows its
 * names come from. A store that refuses throws a `KeychainFailure`.
 */
export const forgetSavedSmbHostPassword = unwrapIpc(() => commands.forgetSavedSmbHostPassword, throwKeychainError)

/**
 * Names the saved SMB host the listing calls `id` and sets the account it's used
 * with; an empty name unnames it and a `null` account clears it. An `address` that
 * names another server MOVES the host there (`src-tauri/src/server_move_smb.rs`);
 * the backend decides, so pass what the field holds.
 */
export const updateSavedSmbHost = forwardIpc(() => commands.updateSavedSmbHost)

/**
 * {@link updateSavedSmbHost} for "Eject and save", the button on its `share_mounted`
 * refusal: a move first takes down every saved share still mounted from the old
 * address, then saves. `attemptId` is the sheet's own ({@link newServerAttemptId}),
 * so {@link cancelServerConnect} calls the run off before the next eject and before
 * the save.
 */
export const ejectAndUpdateSavedSmbHost = forwardIpc(() => commands.ejectAndUpdateSavedSmbHost)

/**
 * Names the saved S3 account the listing calls `id` (its row's id); an empty name
 * unnames it, so it reads as `key id@host` again. The account carries the name: a
 * bucket reads as its own. `endpoint` is the account's provider as the sheet holds
 * it, `null` to leave it: a new "Other S3-compatible" endpoint MOVES the account and
 * every bucket under its key (`src-tauri/src/server_move.rs`), and a changed preset
 * answers `account_changed`. An account nothing is saved under answers `unreachable`.
 */
export const updateSavedS3Account = forwardIpc(() => commands.updateSavedS3Account)

/**
 * Saves the root of the S3 account `accountId` names (the place listing its buckets) when it
 * isn't saved yet, answering whether it is now: what Enter on an S3 account's Servers row
 * runs before the pane opens that root. `false` when nothing under the account is saved.
 */
export const saveS3AccountRoot = forwardIpc(() => commands.saveS3AccountRoot)
