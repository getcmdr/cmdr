// NFS servers: what the add form asks a server before a place exists, its exports
// and who owns the files in one, and the saved place an edit form prefills from. Connecting, cancelling, disconnecting, pinning,
// and forgetting go through the protocol-agnostic `servers.ts`.
//
// The model (a server is the account, each export a place) and the app-path
// grammar: `crates/cmdr-nfs/DETAILS.md`.

import { commands } from '#lib/ipc/bindings.js'
import type { SavedNfsPlace } from '#lib/ipc/bindings.js'
import { forwardIpc } from './ipc-types'

export type { GuessedNfsIdentity, NfsExportList, NfsIdentitySourceWire, SavedNfsPlace } from '#lib/ipc/bindings.js'

/** `listing_refused` is not a dead end: a hand-typed export may still mount. */
export const listNfsExports = forwardIpc(() => commands.listNfsExports)

export const guessNfsIdentity = forwardIpc(() => commands.guessNfsIdentity)

/**
 * The saved NFS place a volume id names, or `null` when none does. It carries the
 * uid, groups, and start folder the servers listing doesn't: what an edit form needs.
 * `displayName` is the SERVER's name, empty when nobody named it.
 *
 * ❗ By the `volumeId` the backend published, ❌ never a frontend twin of the id
 * Rust mints from `(host, port, export)`.
 */
export async function knownNfsPlaceOf(volumeId: string): Promise<SavedNfsPlace | null> {
  return (await commands.getKnownNfsPlaces()).find((place) => place.volumeId === volumeId) ?? null
}
