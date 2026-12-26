// Picks the operation (move or copy) for a drag-and-drop drop, following the platform's file
// manager (the `dropModifiers` convention):
//   - macOS (Finder): Option copies (beats the rest), Cmd or Shift moves (Shift is an
//     accelerator for people coming from Windows)
//   - Windows (Explorer) and Linux: Ctrl copies (beats Shift: Ctrl+Shift is their link, which
//     Cmdr doesn't make), Shift moves
//   - Otherwise, from inside an archive → Copy (its drive is the target's, but taking a file
//     out of an archive isn't a move within one disk, and most archives can't give one up)
//   - Otherwise, into an archive (onto its row or inside it) → Copy (a Move would take the
//     original off the disk, which Finder never does when adding to an archive)
//   - Otherwise, same volume  → Move
//   - Otherwise               → Copy

import type { VolumeInfo } from '#lib/file-explorer/types.js'
import { isPathOnVolume } from '#lib/path/canonical.js'
import { convention } from '#lib/platform/index.js'

/** What a drop starts. The dialog it opens can still switch to another operation. */
export type DropOperation = 'move' | 'copy'

export interface ModifierState {
  altHeld: boolean
  cmdHeld: boolean
  ctrlHeld: boolean
  shiftHeld: boolean
}

/**
 * Returns the volume ID whose `path` is the longest prefix of `path`, or `null` if none matches.
 * Treats `/` specially so it matches everything but loses to longer mounts (`/Volumes/Foo`).
 */
export function findVolumeIdForPath(path: string, volumes: readonly VolumeInfo[]): string | null {
  let best: VolumeInfo | null = null
  for (const v of volumes) {
    if (!v.path) continue
    const matches = isPathOnVolume(path, v.path)
    if (matches && (!best || v.path.length > best.path.length)) {
      best = v
    }
  }
  return best?.id ?? null
}

/**
 * True when source and target paths resolve to the same volume. False if either
 * can't be resolved.
 *
 * Favorites (`category === 'favorite'`) are filtered out before matching: they're
 * picker-only pseudo-volumes whose root is a real local path, so a Desktop→
 * Documents drag is local→local (Move), not cross-volume (Copy). Without the
 * filter, the two favorites would resolve to distinct `fav-*` ids and the drop
 * badge would wrongly show Copy. Same blindness as `resolveSourceVolumeId`; the
 * fix lives at this affinity layer so the raw `findVolumeIdForPath` matcher stays
 * a pure longest-prefix utility.
 */
export function isSameVolume(sourcePath: string, targetPath: string, volumes: readonly VolumeInfo[]): boolean {
  const realVolumes = volumes.filter((v) => v.category !== 'favorite')
  const a = findVolumeIdForPath(sourcePath, realVolumes)
  if (a === null) return false
  return a === findVolumeIdForPath(targetPath, realVolumes)
}

/**
 * True when the user forced Copy (Option on macOS, Ctrl elsewhere), rather than Copy merely being what
 * the rules resolved to. `pickDropOperation` folds this into its answer, so the
 * two can't drift; the distinction matters where a drop needs the user's stated
 * intent, because Copy is also the fallback for an unresolvable source volume
 * (`drag/drag-drop-controller.svelte.ts::isSamePaneNoOpDrop`).
 */
export function isForcedCopyDrag(modifiers: ModifierState): boolean {
  return convention('dropModifiers') === 'optionCopiesCommandMoves' ? modifiers.altHeld : modifiers.ctrlHeld
}

/** True when the user forced Move (Cmd or Shift on macOS, Shift elsewhere). */
function isForcedMoveDrag(modifiers: ModifierState): boolean {
  if (convention('dropModifiers') === 'optionCopiesCommandMoves') return modifiers.cmdHeld || modifiers.shiftHeld
  return modifiers.shiftHeld
}

/**
 * Picks the drop operation. The `sourcePath` should be the first path in the drag (volume affinity is
 * deterministic and matches the common case of single-volume selections). When the source can't be
 * resolved to a volume, falls back to Copy (the safer default).
 */
export function pickDropOperation(opts: {
  sourcePath: string | null
  /** A dragged item sits inside an archive (`pathInsideArchive`): its volume is the drive holding the archive. */
  sourceInsideArchive: boolean
  targetPath: string | null
  /** The drop lands in an archive: onto its row or inside it (`pathCrossesArchiveBoundary`). */
  targetInsideArchive: boolean
  volumes: readonly VolumeInfo[]
  modifiers: ModifierState
}): DropOperation {
  if (isForcedCopyDrag(opts.modifiers)) return 'copy'
  if (isForcedMoveDrag(opts.modifiers)) return 'move'
  if (opts.sourceInsideArchive || opts.targetInsideArchive) return 'copy'
  if (opts.sourcePath && opts.targetPath && isSameVolume(opts.sourcePath, opts.targetPath, opts.volumes)) {
    return 'move'
  }
  return 'copy'
}
