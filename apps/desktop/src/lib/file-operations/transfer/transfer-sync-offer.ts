/**
 * Whether the copy dialog offers Synchronize folders beside its "folders will merge" line, and the
 * request it opens on. A copy never takes away what the source no longer has, so someone who copies
 * a build over the last one collects stale files that clash with nothing; a mirror doesn't.
 *
 * Synchronize compares two whole folders, so the offer stands only where a whole folder was picked:
 * one folder that merges, or everything in the source folder. Any other pick would copy and delete
 * more than the person chose.
 */

import type { VolumeInfo } from '#lib/file-explorer/types.js'
import type { NameFilter } from '#lib/tauri-commands/index.js'
import { capabilitiesForPane, paneRowsAreOsVisible } from '#lib/file-explorer/pane/volume/volume-capabilities.js'
import { beforeFirstDotDot, pathRelativeTo } from '#lib/path/grammar.js'
import { ALL_FILTERS, DEFAULT_OPTIONS } from '#lib/sync/sync-options.js'
import type { SyncDialogRequest } from '#lib/sync/sync-trigger.svelte.js'
import type { DialogOperation } from '../write-operation-types'
import { anchorOnVolume } from './transfer-dialog-utils'

export interface SyncOfferFacts {
  mode: DialogOperation
  /** How many picked folders already exist at the target (`transfer-conflict-check.svelte.ts`). */
  mergeFolderCount: number
  /** The pick is everything in the source folder. */
  isWholeFolder: boolean
  sourcePaths: string[]
  sourceFolderPath: string
  sourceVolumeId: string
  /** Where the box says it goes: a single item's own full target, else the folder all of them go into. */
  target: { volumeId: string; path: string } | null
  volumes: VolumeInfo[]
  homePath: string
  /** Whether the panes show hidden files: a mirror mustn't delete a dotfile nobody saw. */
  includeHidden: boolean
  /** The copy's "Only some files", which the comparison goes on with: the person asked for those alone. */
  onlyFiles?: NameFilter | null
}

interface Side {
  volumeId: string
  path: string
}

export function syncOfferFor(facts: SyncOfferFacts): SyncDialogRequest | null {
  const { mode, mergeFolderCount, isWholeFolder, sourcePaths, sourceFolderPath, sourceVolumeId } = facts
  if (mode !== 'copy' || mergeFolderCount === 0 || !facts.target) return null
  // One folder first, even when it's all its folder holds: the narrower pair deletes less.
  const isOneFolder = sourcePaths.length === 1
  if (!isOneFolder && !isWholeFolder) return null

  const left: Side = { volumeId: sourceVolumeId, path: isOneFolder ? sourcePaths[0] : sourceFolderPath }
  const right: Side = { volumeId: facts.target.volumeId, path: wholePath(facts.target, facts) }
  // Synchronize takes no `..`, and `overlap` couldn't see through one.
  if (beforeFirstDotDot(facts.target.path) !== facts.target.path) return null
  if (!takesWrites(right, facts.volumes) || overlap(left, right, facts.volumes)) return null

  return {
    left,
    right,
    mode: 'mirrorRight',
    // Every knob, since one left out comes from the last sync: an old `*.jpg` filter would hide the
    // very files this is for, and "Size only" would leave a changed file of the same size behind.
    options: {
      ...DEFAULT_OPTIONS,
      includeHidden: facts.includeHidden,
      ...(facts.onlyFiles ? { filter: facts.onlyFiles } : {}),
    },
    // The whole list, or a mirror could delete files its own list doesn't show.
    filters: ALL_FILTERS,
    proposal: null,
    initiator: 'user',
    guard: false,
  }
}

function rootOf(volumeId: string, volumes: VolumeInfo[]): string {
  return volumes.find((v) => v.id === volumeId)?.path ?? '/'
}

/** The box's spelling (on its volume, or `~/…`) as the whole path a pane there would have. */
function wholePath(target: Side, { volumes, homePath }: SyncOfferFacts): string {
  const root = rootOf(target.volumeId, volumes)
  const isOnThisMachine = paneRowsAreOsVisible(capabilitiesForPane(target.volumeId, root).kind)
  const isInHome = target.path === '~' || target.path.startsWith('~/')
  const path = isOnThisMachine && isInHome && homePath !== '' ? homePath + target.path.slice(1) : target.path
  return anchorOnVolume(path, root)
}

/** A mirror writes and deletes there, which an archive or a read-only disk refuses. */
function takesWrites(side: Side, volumes: VolumeInfo[]): boolean {
  const { kind, canWrite } = capabilitiesForPane(side.volumeId, side.path)
  return canWrite && kind !== 'archive' && volumes.find((v) => v.id === side.volumeId)?.mountIsReadOnly !== true
}

/**
 * Whether one folder is the other or holds it, which Synchronize refuses (`facts.rs::roots_overlap`):
 * on one volume, or on two that share this machine's file system. Compared with case folded, as there.
 */
function overlap(a: Side, b: Side, volumes: VolumeInfo[]): boolean {
  const onOsPaths = (side: Side) => paneRowsAreOsVisible(capabilitiesForPane(side.volumeId, side.path).kind)
  if (a.volumeId !== b.volumeId && !(onOsPaths(a) && onOsPaths(b))) return false
  const [left, right] = [a, b].map((side) => anchorOnVolume(side.path, rootOf(side.volumeId, volumes)))
  const folded = { caseSensitive: false }
  return pathRelativeTo(left, right, folded) !== null || pathRelativeTo(right, left, folded) !== null
}
