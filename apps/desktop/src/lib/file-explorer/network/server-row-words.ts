/**
 * The words a Servers row and a saved share's row say, from the facts Rust ships on the
 * entry (`ServerMeta`, `ShareMeta.saved`): the Details cell, its status words included. Pure, and the ONE source of each: the cell renderer, the measurer
 * (through `extCellText`), the row's accessible name, Brief's tooltip, and the MCP tokens
 * all read it, ❌ never a word of their own.
 */

import type { MessageKey } from '#lib/intl/keys.gen.js'
import type { ServerMeta, ServerStatus } from '#lib/ipc/bindings.js'
import { tString } from '#lib/intl/messages.svelte.js'
import { protocolLabel } from '../navigation/filesystem-label'
import type { FileEntry } from '../types'
import { signedInAsLabel } from './signed-in-as-label'

/** The word each status wears in the Servers list. */
const STATUS_KEYS: Record<ServerStatus, MessageKey> = {
  connected: 'servers.hub.status.connected',
  saved: 'servers.hub.status.saved',
  not_connected_yet: 'servers.hub.status.notConnectedYet',
  found_nearby: 'servers.hub.status.foundNearby',
  signed_out: 'servers.hub.status.signedOut',
  waiting_for_key: 'servers.hub.status.waitingForKey',
}

/** The Details cell of a Servers row: "SMB · 192.168.1.111 · as testuser". */
export function wordServerDetails(meta: ServerMeta): string {
  const protocol = protocolLabel(meta.protocol) ?? meta.protocol.toUpperCase()
  return meta.account
    ? tString('fileExplorer.network.servers.detailsWithAccount', {
        protocol,
        address: meta.address,
        account: signedInAsLabel(meta.account),
      })
    : tString('fileExplorer.network.servers.details', { protocol, address: meta.address })
}

/** The status a row shows: a Servers row's server, or a saved share's place. `null` for any other row. */
function rowStatusOf(entry: FileEntry): ServerStatus | null {
  return entry.serverMeta?.status ?? entry.shareMeta?.saved?.status ?? null
}

/**
 * What a row's status says, or `null` for a row with none.
 */
export function rowStatusWords(entry: FileEntry): string | null {
  const status = rowStatusOf(entry)
  return status === null ? null : tString(STATUS_KEYS[status])
}
