// SFTP servers: host-key trust, secrets, and the saved-server list. Connecting
// goes through the protocol-agnostic `servers.ts` (`connectServer` /
// `connectSavedPlace`).
//
// The whole flow, end to end, plus what every outcome means:
// `crates/cmdr-sftp/DETAILS.md` § "Connecting from the frontend".

import { commands } from '#lib/ipc/bindings.js'
import type { KnownSftpServer, SftpHostKeyApprovalResult } from '#lib/ipc/bindings.js'
import { throwKeychainError } from '#lib/servers/keychain-failure.js'
import { forwardIpc, unwrapVoidIpc } from './ipc-types'

export type { HostKeyPrompt, KnownSftpServer, SftpHostKeyApprovalResult } from '#lib/ipc/bindings.js'
export type { SftpHostKeyIdentity, SftpSignInReply, SftpUnattendedReconnect, SignInWith } from '#lib/ipc/bindings.js'

/**
 * Records a host key the user approved, and only if the server still presents it.
 *
 * Returns `recorded` when the key is now trusted (dial again for a fresh
 * connect), `superseded` when the server presents a different key than
 * the one shown (nothing was written; start over on the key it carries), or
 * `unreachable` when the server couldn't be re-asked.
 */
export async function approveSftpHostKey(prompt: {
  host: string
  port: number
  algorithm: string
  fingerprint: string
}): Promise<SftpHostKeyApprovalResult> {
  return await commands.approveSftpHostKey(prompt.host, prompt.port, prompt.algorithm, prompt.fingerprint)
}

/**
 * Drops the approval for one host key, so the next connection to that server is
 * first contact again. Returns whether anything was there.
 */
export const forgetSftpHostKey = forwardIpc(() => commands.forgetSftpHostKey)

/** Every SSH host key this machine has approved, for a settings screen. */
export const listTrustedSftpHostKeys = forwardIpc(() => commands.listTrustedSftpHostKeys)

/**
 * Saves the secret for one account on one server, so the next connection is silent.
 *
 * This call is the "remember the secret" switch: its meaning is exactly "put this in
 * the Keychain". `hasServerSecret` reads the switch back, `forgetServerSecret` turns
 * it off (both in `servers.ts`), and there's no second flag that could disagree with
 * the store.
 *
 * One entry per account, whatever the rung uses it for: the backend offers it as the
 * password on the password and keyboard-interactive rungs, and as the key file's
 * passphrase on the key-file rung. Remembering it makes an unattended reconnect
 * possible on those rungs; turning one on is the other switch (`autoReconnect`).
 *
 * Throws a `KeychainFailure` if the store refused.
 */
export const saveSftpCredentials = unwrapVoidIpc(() => commands.saveSftpCredentials, throwKeychainError)

/**
 * Every host the person named in `~/.ssh/config`, resolved. Read afresh per call; empty when
 * there's no such file.
 */
export const listSshConfigHosts = forwardIpc(() => commands.listSshConfigHosts)

/** A saved server with every switch spelled out, which is what a picker or an edit form needs. */
export type SavedSftpServer = KnownSftpServer & { autoReconnect: boolean; pinned: boolean }

/**
 * Every SFTP server the user has connected to.
 *
 * `autoReconnect` and `pinned` are typed optional on the generated
 * `KnownSftpServer` because a file written before either existed omits it. This
 * is the one place both gaps are closed, and they close the OPPOSITE way:
 * `autoReconnect` defaults ON (SFTP has always reconnected on its own, so
 * reading a missing field as off would switch it off under every server saved so
 * far) and `pinned` defaults OFF (nothing was in the switcher before pins, so on
 * would drop every saved server into it at once). ❌ Nowhere else should be
 * spelling either default.
 */
export async function getKnownSftpServers(): Promise<SavedSftpServer[]> {
  const servers = await commands.getKnownSftpServers()
  return servers.map((server) => ({
    ...server,
    autoReconnect: server.autoReconnect ?? true,
    pinned: server.pinned ?? false,
  }))
}

/**
 * Whether a mounted SFTP volume can actually come back on its own as it stands.
 *
 * The backend's own answer to "auto-reconnect is on and nothing happens", so no UI
 * has to derive it from a rung plus a credential check. `needs_stored_secret` is the
 * one to warn about: the switch is on, this volume signs in from the secret store,
 * and nothing is stored. `rung_cannot` means the server asks its own questions every
 * time, so remembering a secret wouldn't help.
 *
 * `null` when nothing SFTP is mounted under that id: the answer depends on which
 * credential proved the live session, and there isn't one. Ask when a banner
 * renders rather than polling; it can reach the Keychain.
 */
export const getSftpUnattendedReconnect = forwardIpc(() => commands.getSftpUnattendedReconnect)

/**
 * Signs back in on a REGISTERED SFTP volume with what the person picked: a password, a key
 * file's passphrase, their agent's keys, or a key file.
 *
 * SFTP's own beside `reconnectVolumeWithCredentials`, which can carry neither a key nor why
 * the server said no. `attemptId` is the caller's, for `cancelServerConnect`. A picked key is
 * saved on the server once it connected; a cancelled round saves nothing.
 */
export const signInToSftpVolume = forwardIpc(() => commands.signInToSftpVolume)
