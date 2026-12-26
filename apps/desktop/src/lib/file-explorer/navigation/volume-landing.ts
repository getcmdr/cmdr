/**
 * Where a volume opens when nobody named a folder and nothing is remembered about it.
 *
 * Rust decides it (`crates/cmdr-network/src/server_places.rs`), and the volume row carries the answer as
 * `landingPath`. ❗ An SFTP server with no start folder opens in the account's home folder,
 * which only a connect learns, and the row catches up a debounce later. So for SFTP the
 * backend is asked at the moment of landing, or a server opened right after its connect
 * would open its root.
 */

import { placeLanding } from '#lib/tauri-commands/index.js'
import { getAppLogger } from '#lib/logging/logger.js'
import { volumeScheme } from '#lib/volume-scheme.js'
import type { VolumeInfo } from '../types'

const log = getAppLogger('servers')

/** The landing of `volumeId`, or `null` for its root. */
export async function landingOfVolume(volumeId: string, volumes: readonly VolumeInfo[]): Promise<string | null> {
  const listed = volumes.find((volume) => volume.id === volumeId)?.landingPath ?? null
  if (volumeScheme(volumeId) !== 'sftp') return listed
  try {
    return await placeLanding(volumeId)
  } catch (e) {
    log.warn('Asking for the landing of {volumeId} broke down: {error}', { volumeId, error: e })
    return listed
  }
}
