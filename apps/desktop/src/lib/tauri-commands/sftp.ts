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
export type { SftpHostKeyIdentity, SftpUnattendedReconnect } from '#lib/ipc/bindings.js'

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

export const forgetSftpHostKey = forwardIpc(() => commands.forgetSftpHostKey)

export const listTrustedSftpHostKeys = forwardIpc(() => commands.listTrustedSftpHostKeys)

export const saveSftpCredentials = unwrapVoidIpc(() => commands.saveSftpCredentials, throwKeychainError)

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

export const getSftpUnattendedReconnect = forwardIpc(() => commands.getSftpUnattendedReconnect)
