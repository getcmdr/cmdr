/**
 * The text of a result's folder, as its row shows it and as the Path column measures it: one source,
 * so a track sized to its demand always fits its text. Reactive on the volume list, which names the
 * start of a path on a server or a phone.
 */
import type { VolumeInfo } from '#lib/file-explorer/types.js'
import { constructMtpPath, parseMtpPath } from '#lib/mtp/mtp-path-utils.js'
import { pathRelativeTo, schemeUrlRoot } from '#lib/path/grammar.js'
import { getVolumes } from '#lib/stores/volume-store.svelte.js'
import { displayPath } from '#lib/utils/display-path.js'

/**
 * A folder as a person reads it. One on a server or a phone starts with its volume's name
 * (`Test phone/DCIM`), since `mtp://0-5/65537` names nothing they know.
 */
export function resultPathText(path: string): string {
  if (schemeUrlRoot(path) === null) return displayPath(path)
  const root = schemeVolumeRoot(path, getVolumes())
  const inside = displayPath(pathRelativeTo(path, root.path) ?? '')
  return inside === '' ? root.name : `${root.name}/${inside}`
}

/**
 * The volume a `scheme://` path is on. The deepest listed root holding it wins, as in the backend
 * (`server_volume_for_path`): an S3 bucket's own place over its account's. A volume that left the
 * list has no name to show, so its address stands in.
 */
function schemeVolumeRoot(path: string, volumes: readonly VolumeInfo[]): { name: string; path: string } {
  let best: VolumeInfo | undefined
  for (const volume of volumes) {
    // A favorite is a folder on a volume, ❌ not a root.
    if (volume.category === 'favorite' || pathRelativeTo(path, volume.path) === null) continue
    if (best === undefined || volume.path.length > best.path.length) best = volume
  }
  if (best !== undefined) return best
  // A phone's storage is part of its root (`mtp://0-5/65537`); for the rest, it's the authority.
  const mtp = parseMtpPath(path)
  const root = mtp ? constructMtpPath(mtp.deviceId, mtp.storageId) : (schemeUrlRoot(path) ?? path)
  return { name: displayPath(root).replace(/\/$/, ''), path: root }
}
