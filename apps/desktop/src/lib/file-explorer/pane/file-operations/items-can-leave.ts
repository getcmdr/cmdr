/**
 * Whether anything in a pane can be removed at all, by trash or by delete, for a surface that offers
 * to take the originals away ("Move into the archive"). Which of the two it would be is
 * `paneOffersTrash`'s answer (`trash-availability.ts`).
 */

import type { VolumeInfo } from '../../types'
import { capabilitiesForPane } from '../volume/volume-capabilities'

/**
 * `false` inside a read-only archive (tar, 7z), a `.git` or restic snapshot, and on a drive mounted
 * read-only. A volume missing from the list answers `true`: the backend refuses honestly.
 */
export function paneLetsItemsGo(volumeId: string, panePath: string, volumes: readonly VolumeInfo[]): boolean {
  if (!capabilitiesForPane(volumeId, panePath).canWrite) return false
  return volumes.find((v) => v.id === volumeId)?.mountIsReadOnly !== true
}
