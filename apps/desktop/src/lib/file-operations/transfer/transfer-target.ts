/** Resolve where a transfer lands, one item's complete target or the folder several go into, before preflight or dispatch. */
import type { VolumeInfo } from '#lib/file-explorer/types.js'
import { capabilitiesForPane } from '#lib/file-explorer/pane/volume/volume-capabilities.js'
import { listedOsVolumeHolding } from '#lib/file-explorer/pane/volume/volume-holding.js'
import { isPathOnVolume } from '#lib/path/canonical.js'
import { isLocalPath, parsePath, typedSeparators } from '#lib/path/grammar.js'
import { DEFAULT_VOLUME_ID } from '#lib/tauri-commands/index.js'
import {
  containingFolder,
  getFolderName,
  resolveTransferFilename,
  toVolumeRelativePath,
  trimmedTarget,
} from './transfer-dialog-utils'

function volumeRoot(volumes: VolumeInfo[], id: string): string {
  return volumes.find((v) => v.id === id)?.path ?? '/'
}

function parentForVolume(parent: string, root: string, localTarget: boolean): string {
  return localTarget || isPathOnVolume(parent, root) ? toVolumeRelativePath(parent, root) : parent
}

/**
 * The typed destination with its separators turned, and how it's anchored: relative (from the
 * source folder), or absolute. A drive or share path (`C:/…`, `//nas/share/…`) can only be this
 * machine's, whatever volume is picked; a `/…` is the picked volume's own.
 */
function readEntered(
  enteredPath: string,
  ownName: string,
): { entered: string; relative: boolean; onThisMachine: boolean } {
  const entered = typedSeparators(trimmedTarget(enteredPath, ownName))
  const kind = parsePath(entered)?.kind
  const onThisMachine = kind === 'drive' || kind === 'unc'
  const relative = !entered.startsWith('/') && !entered.startsWith('~/') && !onThisMachine
  return { entered, relative, onThisMachine }
}

/**
 * The volume for a typed drive or share path no listed root holds: the picked one when the
 * list doesn't know its root (a share nobody mapped, which a pane reaches by its UNC path and
 * which has no row), else the boot drive. Either way the path goes on whole, and the backend
 * refuses it if it's another volume's: ❌ never anchored on a root it isn't under.
 */
function fallbackVolume(parent: string, pickedId: string, volumes: VolumeInfo[]): string {
  const picked = volumes.find((v) => v.id === pickedId)
  if (picked === undefined && pickedId !== DEFAULT_VOLUME_ID && isLocalPath(parent)) return pickedId
  return DEFAULT_VOLUME_ID
}

/** Whether the target is an OS path on this machine: a relative one follows the source's kind. */
function isLocalTarget(args: {
  entered: string
  relative: boolean
  onThisMachine: boolean
  sourceIsLocal: boolean
  selectedVolumeId: string
  volumes: VolumeInfo[]
}): boolean {
  const { entered, relative, onThisMachine, sourceIsLocal, selectedVolumeId, volumes } = args
  if (relative) return sourceIsLocal
  if (entered.startsWith('~/') || onThisMachine) return true
  return capabilitiesForPane(selectedVolumeId, volumeRoot(volumes, selectedVolumeId)).kind === 'local'
}

/**
 * The volume a local target's parent sits on, and the parent spelled on that volume's root.
 * A path below a row's alias root (`\\nas\media\x` for `Z:`, a share's second mount) comes
 * back spelled on that row's root, so it anchors on the row (#1391).
 */
function anchorLocalTarget(
  parent: string,
  volumeId: string,
  volumes: VolumeInfo[],
): { volumeId: string; parent: string } {
  const held = listedOsVolumeHolding(parent, volumes)
  if (held) return { volumeId: held.volume.id, parent: held.path }
  return { volumeId: fallbackVolume(parent, volumeId, volumes), parent }
}

/** The target folder as a whole path: the volume's root joined to its volume-relative `path`. */
function fullParentPath(root: string, path: string): string {
  // A drive or share path off every listed root stays whole (`toVolumeRelativePath`).
  const keptWhole = !path.startsWith('/')
  if (root === '/' || keptWhole) return path
  return `${root.replace(/\/+$/, '')}${path === '/' ? '' : path}`
}

export function resolveTransferTarget(args: {
  enteredPath: string
  sourceFolderPath: string
  sourcePath: string
  sourceVolumeId: string
  selectedVolumeId: string
  volumes: VolumeInfo[]
  homePath: string
}): { parent: string; name: string; volumeId: string; path: string; fullPath: string } | null {
  const { enteredPath, sourceFolderPath, sourcePath, sourceVolumeId, selectedVolumeId, volumes, homePath } = args
  const { entered, relative, onThisMachine } = readEntered(enteredPath, getFolderName(sourcePath))
  const sourceRoot = volumeRoot(volumes, sourceVolumeId)
  const sourceFolder = containingFolder(sourcePath) ?? sourceFolderPath
  const sourceIsLocal = capabilitiesForPane(sourceVolumeId, sourceFolder).kind === 'local'
  const named = resolveTransferFilename(
    entered,
    sourceIsLocal ? sourceFolder : parentForVolume(sourceFolder, sourceRoot, false),
    homePath,
    getFolderName(sourcePath),
  )
  if (!named) return null
  const localTarget = isLocalTarget({ entered, relative, onThisMachine, sourceIsLocal, selectedVolumeId, volumes })
  const pickedId = relative ? sourceVolumeId : selectedVolumeId
  const anchored = localTarget
    ? anchorLocalTarget(named.parent, pickedId, volumes)
    : { volumeId: pickedId, parent: named.parent }
  const root = volumeRoot(volumes, anchored.volumeId)
  const path = parentForVolume(anchored.parent, root, localTarget)
  // No place on the volume (`toVolumeRelativePath`): no target, so the box refuses to
  // confirm. ❌ Never sent on: the backend anchors an empty path at the volume's root.
  if (path === '') return null
  return {
    ...named,
    volumeId: anchored.volumeId,
    path,
    fullPath: `${fullParentPath(root, path).replace(/\/+$/, '')}/${named.name}`,
  }
}

/**
 * The folder whose disk the free-space figure beside the picker reads: the destination folder
 * on an OS-path volume, since below a mount inside the volume (a folder mount of `D:` on `C:`,
 * a share's second mount) the volume's root is another disk (#1392). The backend answers for
 * the nearest folder that exists, so a folder the copy will create reads its parent's disk.
 * Any other volume reads its root, as its space has nothing to do with a folder.
 */
export function spaceFolderOf(args: {
  volumeRoot: string
  target: { fullPath: string } | null
  targetPath: string
}): string {
  const { volumeRoot, target, targetPath } = args
  if (!isLocalPath(volumeRoot)) return volumeRoot
  if (target) return containingFolder(target.fullPath) ?? volumeRoot
  if (!targetPath.startsWith('/')) return volumeRoot
  return volumeRoot === '/' ? targetPath : `${volumeRoot.replace(/\/+$/, '')}${targetPath === '/' ? '' : targetPath}`
}

/**
 * A single-item Move whose target stays in the item's own folder on the same volume
 * is a rename, so the pane's rename flow runs it (`dialog-state.svelte.ts`): the
 * same conflict and extension asks as F2, a case-only change on a case-folding
 * volume, and one undo row. S3 keeps the transfer, which is what its rename runs on.
 */
export function isRenameInPlace(args: {
  target: { volumeId: string; fullPath: string } | null
  sourcePath: string
  sourceVolumeId: string
}): boolean {
  const { target, sourcePath, sourceVolumeId } = args
  if (!target || target.volumeId !== sourceVolumeId) return false
  const sourceFolder = containingFolder(sourcePath)
  if (sourceFolder === null || capabilitiesForPane(sourceVolumeId, sourceFolder).kind === 's3') return false
  const trim = (path: string) => path.replace(/\/+$/, '') || '/'
  return trim(containingFolder(target.fullPath) ?? '') === trim(sourceFolder) && target.fullPath !== sourcePath
}

/**
 * Where several items (or an archive) go: the box's text with its separators turned. A Windows
 * drive or share folder names its own volume, whatever is picked, as a single item's does; any
 * other text is the picked volume's to read. Nothing is normalized: a `..` is the backend's.
 */
export function resolveTransferFolder(args: { enteredPath: string; selectedVolumeId: string; volumes: VolumeInfo[] }): {
  volumeId: string
  path: string
} {
  const { enteredPath, selectedVolumeId, volumes } = args
  const entered = typedSeparators(enteredPath)
  const parsed = parsePath(entered.trim())
  if (parsed?.root == null || (parsed.kind !== 'drive' && parsed.kind !== 'unc')) {
    return { volumeId: selectedVolumeId, path: entered }
  }
  // The root in the grammar's spelling (`d:` → `D:/`), the names after it as typed.
  const folder = parsed.root + entered.trim().slice(parsed.root.length)
  const anchored = anchorLocalTarget(folder, selectedVolumeId, volumes)
  return {
    volumeId: anchored.volumeId,
    path: toVolumeRelativePath(anchored.parent, volumeRoot(volumes, anchored.volumeId)),
  }
}
