/**
 * The pills of a result's folder, as the row draws them and as the Path column measures them: one
 * source, so a track sized to its demand always fits its strip. Reactive on the volume list, which
 * names the first pill of a path on a server or a phone.
 */
import { hostPathFlavor } from '#lib/path/grammar.js'
import { getVolumes } from '#lib/stores/volume-store.svelte.js'
import { splitPath, type Segment } from './path-pills-layout'

export function resultPathSegments(path: string): Segment[] {
  return splitPath(path, hostPathFlavor(), getVolumes())
}
