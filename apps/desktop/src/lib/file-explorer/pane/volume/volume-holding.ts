/** Which listed volume holds an OS path, by its row's root: the one rule navigation and the transfer target share. */
import type { VolumeInfo } from '../../types'
import { isPathOnVolume } from '#lib/path/canonical.js'
import { pathRelativeTo } from '#lib/path/grammar.js'
import { paneRowsAreOsVisible, volumeKindOf } from './volume-capabilities'

/** A listed volume holding a path, and that path spelled on the row's own root. */
export interface HeldPath {
  volume: VolumeInfo
  /** The path as the row's root spells it: the input itself, or rebased off an alias root. */
  path: string
}

/**
 * The listed volume whose root holds `path`, the longest root winning, among the rows whose
 * paths are OS paths: local drives AND shares (a mapped drive's row is a `network` one, read
 * off the row by `volumeKindOf`, so a share never passes for "not this machine's", #1384).
 * `undefined` when no listed root holds it: a share nobody mapped, or a drive the list
 * hasn't caught up with.
 *
 * A row's alias roots (`VolumeInfo.aliasRoots`, the backend's other spellings of its root: a
 * mapped drive's UNC root, a second letter on the share, a share's second macOS mount) hold
 * paths too, and such a path comes back rebased onto the row's root (`//nas/media/x` on
 * `Z:/`'s row reads `Z:/x`), so the drop policy and the transfer target read it against the
 * root they know (#1391).
 *
 * By whole components. A path spelled in another case than the row's root still names it when
 * the row is mounted at a folder of a disk that folds case (`mountFolds`), and comes back
 * spelled on the row's own root, so what reads it after (the transfer target's volume-relative
 * path, `commitPathFromListing`'s drop policy) compares exactly. An alias root follows the row's
 * case rule, and is rebased the same way.
 */
export function listedOsVolumeHolding(path: string, volumes: readonly VolumeInfo[]): HeldPath | undefined {
  let best: { volume: VolumeInfo; root: string; alias: boolean } | undefined
  const rows = volumes.filter(
    (volume) =>
      volume.category !== 'favorite' && paneRowsAreOsVisible(volumeKindOf(volume.id, volume.fsType, volume.category)),
  )
  for (const volume of rows) {
    const respelled =
      !isPathOnVolume(path, volume.path) &&
      pathRelativeTo(path, volume.path, { caseSensitive: false }) !== null &&
      mountFolds(volume, rows)
    const candidates = [
      { root: volume.path, alias: respelled },
      ...(volume.aliasRoots ?? [])
        .filter((root) => isPathOnVolume(path, root, { caseSensitive: volume.caseSensitive ?? true }))
        .map((root) => ({ root, alias: true })),
    ]
    for (const { root, alias } of candidates) {
      if (!alias && !isPathOnVolume(path, root)) continue
      if (best === undefined || trimmed(root).length > trimmed(best.root).length) best = { volume, root, alias }
    }
  }
  if (best === undefined) return undefined
  return { volume: best.volume, path: best.alias ? rebased(path, best.root, best.volume.path) : path }
}

/**
 * Whether `volume` is mounted at a folder of a listed disk that doesn't tell `Data` from `data`.
 * The disk holding the mount point answers, ❌ never the mounted volume: a FAT stick folds, but at
 * `/media/x/Data` on a Linux disk it's another folder than `/media/x/data` beside it. A drive or
 * share root sits in no folder, so it never folds here (the grammar spells a drive letter one way).
 */
function mountFolds(volume: VolumeInfo, rows: readonly VolumeInfo[]): boolean {
  let under: VolumeInfo | undefined
  for (const row of rows) {
    if (trimmed(row.path).length >= trimmed(volume.path).length || !isPathOnVolume(volume.path, row.path)) continue
    if (under === undefined || trimmed(row.path).length > trimmed(under.path).length) under = row
  }
  return under?.caseSensitive === false
}

function trimmed(root: string): string {
  return root.replace(/\/+$/, '')
}

/** `path` (under `aliasRoot`) spelled on `rowRoot`: `//nas/media/x` from `//nas/media/` onto `Z:/` is `Z:/x`. */
function rebased(path: string, aliasRoot: string, rowRoot: string): string {
  const rest = pathRelativeTo(path, aliasRoot, { caseSensitive: false }) ?? ''
  if (rest === '') return rowRoot
  return `${trimmed(rowRoot)}/${rest}`
}
