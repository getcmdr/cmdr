/**
 * The ways out of a pane that lead through the Servers list to the add sheet.
 *
 * - A place whose server was removed (`addServer` in `pane/connect/place-connect.svelte.ts`):
 *   the add sheet, filled in from the place's path.
 * - An NFS server-refusal screen (`nfsMountRefused`): the server turned this Mac's mount away,
 *   and Cmdr's own NFS client often gets in where the mount can't. So "Connect through
 *   Servers" opens the SAVED place that server and export already are, when one is (the pane
 *   lands on it and dials, as a Servers row's open does), else takes the pane to the Servers
 *   list and opens the add sheet on that server, NFS toggled, its export filled in.
 *
 * ❗ An NFS server comes from the mount table (`NfsMountSource`, the share's `f_mntfromname`),
 * typed across IPC, ❌ never read out of the screen's words or asked of the server. Which
 * saved place it is, is the backend's match (`savedNfsPlaceForMount`), ❌ never one made here.
 */

import type { NfsMountSource } from '#lib/ipc/bindings.js'
import {
  openAddServerSheet,
  type AddedServer,
  type ConnectedPlace,
  type SmbHandOff,
} from '#lib/servers/open-sign-in.js'
import { savedNfsPlaceForMount } from '#lib/tauri-commands/index.js'
import { getAppLogger } from '#lib/logging/logger.js'

const log = getAppLogger('servers')

/** The server a pane wants added: an NFS mount's, or a removed one's `address` (`null` when its path names none). */
export type ServerToAdd = NfsMountSource | { address: string | null }

/** Where each way the sheet can end lands, for the pane that showed the refusal. */
export interface NfsRefusalDeps {
  /**
   * Lands the pane on the saved place `volumeId`, the way a switcher pick or a Servers row's
   * open does (at its start folder, dialing it there). Answers whether it landed: `false`
   * (the place left the volume list, or it's still connecting) falls back to the add sheet.
   */
  openSavedPlace: (volumeId: string) => Promise<boolean>
  /** Takes the pane to the Servers list. */
  showServersList: () => void
  /** Puts the pane on the place an "Add and open" connected. */
  openPlace: (place: ConnectedPlace) => void
  /** Opens an SMB add's share list in the pane (the person flipped the toggle to SMB). */
  openSmbHandOff: (handOff: SmbHandOff) => void
  /** Selects the row an "Add" saved, once the Servers list lists it. */
  selectAddedServer: (serverId: string) => void
}

/**
 * The address the add sheet opens on: `nfs://<host><export>`, which its NFS form reads as the
 * host plus the export path, kept whole for the backend to split against the export list.
 * An IPv6 host goes in brackets, the way a URL spells one.
 */
export function nfsAddressOf(server: NfsMountSource): string {
  const host = server.host.includes(':') ? `[${server.host}]` : server.host
  return `nfs://${host}${server.export}`
}

/**
 * Opens the saved place the mount comes from, when one matches. Otherwise takes the pane to
 * the Servers list, then, when the mount table named the server, opens the NFS add sheet on
 * it. Resolves when the sheet closes, so the caller runs it detached; ❗ it never rejects: a
 * lookup or a sheet that broke down is logged, and the pane stays on the list.
 */
export async function connectThroughServers(deps: NfsRefusalDeps, server: ServerToAdd | null): Promise<void> {
  if (server && 'host' in server) {
    const volumeId = await savedPlaceOf(server)
    if (volumeId !== null && (await deps.openSavedPlace(volumeId))) return
  }
  deps.showServersList()
  if (!server) return
  try {
    await openAddServerSheet({
      ...('host' in server
        ? { prefill: nfsAddressOf(server), protocol: 'nfs' as const }
        : { prefill: server.address ?? undefined }),
      onSmbHandOff: (handOff) => {
        deps.openSmbHandOff(handOff)
      },
      onConnected: (place) => {
        deps.openPlace(place)
      },
      onAdded: (added: AddedServer) => {
        deps.selectAddedServer(added.serverId)
      },
    })
  } catch (error) {
    log.warn("Couldn't open the add sheet from a refusal: {error}", { error })
  }
}

/** The saved place `server` is, or `null` for none, and for a lookup that broke down (the sheet is harmless). */
async function savedPlaceOf(server: NfsMountSource): Promise<string | null> {
  try {
    return await savedNfsPlaceForMount(server)
  } catch (error) {
    log.warn("Couldn't look up a saved place for an NFS refusal: {error}", { error })
    return null
  }
}
