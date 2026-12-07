/** Resolve the complete single-item Copy/Move target before preflight or dispatch. */
import type { VolumeInfo } from '#lib/file-explorer/types.js'
import { capabilitiesForPane } from '#lib/file-explorer/pane/volume/volume-capabilities.js'
import { listedOsVolumeHolding } from '#lib/file-explorer/pane/volume/volume-holding.js'
import { isPathOnVolume } from '#lib/path/canonical.js'
import { isLocalPath, parsePath, typedSeparators } from '#lib/path/grammar.js'
import { DEFAULT_VOLUME_ID } from '#lib/tauri-commands/index.js'
import { containingFolder, getFolderName, resolveTransferFilename, toVolumeRelativePath } from './transfer-dialog-utils'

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
function readEntered(enteredPath: string): { entered: string; relative: boolean; onThisMachine: boolean } {
  const entered = typedSeparators(enteredPath.trim())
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
  const { entered, relative, onThisMachine } = readEntered(enteredPath)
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
  const selectedRoot = volumeRoot(volumes, selectedVolumeId)
  const localTarget = relative
    ? sourceIsLocal
    : entered.startsWith('~/') || onThisMachine || capabilitiesForPane(selectedVolumeId, selectedRoot).kind === 'local'
  let volumeId = relative ? sourceVolumeId : selectedVolumeId
  let parent = named.parent
  if (localTarget) {
    // A path below a row's alias root (`\\nas\media\x` for `Z:`, a share's second mount)
    // comes back spelled on that row's root, so it anchors on the row (#1391).
    const held = listedOsVolumeHolding(named.parent, volumes)
    volumeId = held?.volume.id ?? fallbackVolume(named.parent, volumeId, volumes)
    if (held) parent = held.path
  }
  const root = volumeRoot(volumes, volumeId)
  const path = parentForVolume(parent, root, localTarget)
  // No place on the volume (`toVolumeRelativePath`): no target, so the box refuses to
  // confirm. ❌ Never sent on: the backend anchors an empty path at the volume's root.
  if (path === '') return null
  // A drive or share path off every listed root stays whole (`toVolumeRelativePath`).
  const keptWhole = !path.startsWith('/')
  const fullParent = root === '/' || keptWhole ? path : `${root.replace(/\/+$/, '')}${path === '/' ? '' : path}`
  return {
    ...named,
    volumeId,
    path,
    fullPath: `${fullParent.replace(/\/+$/, '')}/${named.name}`,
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
