/**
 * What a path on a server or a phone starts with for a person: its name (`Test phone/DCIM`), ❌ never
 * its address, which names nothing they know. The backend's rows get the same names (`PlaceName`).
 */

import type { PlaceName } from '#lib/ipc/bindings.js'
import { deviceVolumeLabel } from '#lib/adb/adb-volume-label.js'
import { tString } from '#lib/intl/messages.svelte.js'
import { parseMtpPath, constructMtpPath } from '#lib/mtp/mtp-path-utils.js'
import { pathRelativeTo, schemeUrlRoot } from '#lib/path/grammar.js'
import { getVolumes } from '#lib/stores/volume-store.svelte.js'

/** The deepest of `places` that `path` is on, `null` for a path on this computer. */
export function placeOf(path: string, places: readonly PlaceName[]): PlaceName | null {
  if (schemeUrlRoot(path) === null) return null
  const holding = places.filter(({ root }) => pathRelativeTo(path, root) !== null)
  return holding.reduce<PlaceName | null>(
    (best, next) => (best && best.root.length >= next.root.length ? best : next),
    null,
  )
}

/**
 * Every server and phone in the volume list, and one for each of `paths` that none of them holds: a
 * phone that was unplugged, or a server left out of the list. Those have no name to look up, so a
 * phone is called what it is, and a server goes by its host. The switcher's labels, so one phone over
 * both MTP and ADB reads as two places. Reactive.
 */
export function namedPlaces(paths: readonly string[]): PlaceName[] {
  const volumes = getVolumes()
  const places = volumes
    // A favorite is a folder on a volume, ❌ not a root.
    .filter(({ category, path }) => category !== 'favorite' && schemeUrlRoot(path) !== null)
    .map((volume) => ({ root: volume.path, name: deviceVolumeLabel(volume, volumes) }))
  for (const path of paths) {
    const root = schemeUrlRoot(path)
    if (root === null || placeOf(path, places) !== null) continue
    places.push(unlisted(path, root))
  }
  return places
}

function unlisted(path: string, root: string): PlaceName {
  const mtp = parseMtpPath(path)
  // A phone's storage is part of its root (`mtp://0-5/65537`).
  if (mtp) return { root: constructMtpPath(mtp.deviceId, mtp.storageId), name: tString('mtp.deviceFallbackName') }
  if (root.startsWith('mtp://')) return { root, name: tString('mtp.deviceFallbackName') }
  if (root.startsWith('adb://')) return { root, name: tString('adb.unnamedPhone') }
  const host = /^[^:]+:\/\/(?:.*@)?(.*?)(?::\d+)?\/?$/.exec(root)?.[1]
  return { root, name: host ?? root }
}
