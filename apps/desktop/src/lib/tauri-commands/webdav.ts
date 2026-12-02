// WebDAV servers: certificate pins, secrets, and the saved-server list.
// Connecting goes through the protocol-agnostic `servers.ts` (`connectServer` /
// `connectSavedPlace`).
//
// The whole flow, end to end, plus what every outcome means:
// `crates/cmdr-webdav/DETAILS.md`.

import { commands } from '#lib/ipc/bindings.js'
import type { KnownWebdavServer } from '#lib/ipc/bindings.js'
import { throwKeychainError } from '#lib/servers/keychain-failure.js'
import { forwardIpc, unwrapVoidIpc } from './ipc-types'

export type {
  CertificatePrompt,
  KnownWebdavServer,
  TrustedCertificate,
  WebdavUnattendedReconnect,
} from '#lib/ipc/bindings.js'

/**
 * Pins the certificate a person approved, exactly as the prompt showed it, so the next dial to that server trusts
 * it although macOS doesn't. Dial again after it.
 *
 * No second handshake, unlike `approveSftpHostKey`: only this exact fingerprint is ever trusted, so if the server
 * has moved to another certificate since, the next dial comes back on that one as `changed`.
 */
export async function approveWebdavCertificate(prompt: {
  host: string
  port: number
  fingerprint: string
}): Promise<void> {
  await commands.approveWebdavCertificate(prompt.host, prompt.port, prompt.fingerprint)
}

export const forgetWebdavCertificate = forwardIpc(() => commands.forgetWebdavCertificate)

export const listTrustedWebdavCertificates = forwardIpc(() => commands.listTrustedWebdavCertificates)

export const saveWebdavCredentials = unwrapVoidIpc(() => commands.saveWebdavCredentials, throwKeychainError)

/** A saved server with every switch spelled out, which is what a picker or an edit form needs. */
export type SavedWebdavServer = KnownWebdavServer & { autoReconnect: boolean; pinned: boolean }

/**
 * Every WebDAV server the user has connected to.
 *
 * `autoReconnect` and `pinned` are typed optional on the generated
 * `KnownWebdavServer` because a file written before either existed omits it.
 * This is the one place both gaps are closed, and they close the OPPOSITE way:
 * `autoReconnect` defaults ON, `pinned` defaults OFF (nothing was in the switcher
 * before pins, so on would drop every saved server into it at once).
 * ❌ Nowhere else should be spelling either default.
 */
export async function getKnownWebdavServers(): Promise<SavedWebdavServer[]> {
  const servers = await commands.getKnownWebdavServers()
  return servers.map((server) => ({
    ...server,
    autoReconnect: server.autoReconnect ?? true,
    pinned: server.pinned ?? false,
  }))
}

export const getWebdavUnattendedReconnect = forwardIpc(() => commands.getWebdavUnattendedReconnect)
