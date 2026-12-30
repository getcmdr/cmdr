/** Whether the file search can look through a volume at all. */

import { capabilitiesFor } from '#lib/file-explorer/pane/volume/volume-capabilities.js'

/**
 * `false` where search says "Cmdr can't search … yet": no index can serve the volume (a server over
 * SFTP, WebDAV, or S3), and Enter doesn't walk it either. Off the volume's capability record (the
 * backend's published answer, per-kind table beneath it), the one the switcher's index badge reads.
 * It needs a positive "no": without a volume to look up, search is offered.
 */
export function canSearchVolume(volumeId: string): boolean {
  return volumeId === '' || capabilitiesFor(volumeId).canBeIndexed
}
