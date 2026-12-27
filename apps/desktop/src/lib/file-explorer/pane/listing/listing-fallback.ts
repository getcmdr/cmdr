/**
 * Where a pane lands once the folder it showed is gone: on the volume that owns the
 * fallback path, which isn't always the pane's own.
 */
import { resolvePathVolume } from '#lib/tauri-commands/index.js'
import { getAppLogger } from '#lib/logging/logger.js'
import type { ListingLoaderDeps } from './listing-loader-types'

const log = getAppLogger('fileExplorer')

export interface ListingFallback {
  navigateToFallback: (validPath: string | null) => void
  /** Lands on `target` in the pane's own volume. */
  landOnFallback: (target: string) => void
}

export function createListingFallback(
  deps: Pick<ListingLoaderDeps, 'getVolumeId' | 'onVolumeChange' | 'setCurrentPath'>,
  load: (path: string) => void,
): ListingFallback {
  /**
   * Navigates to a fallback path after the current path became invalid.
   *
   * The walk-up that produced `validPath` can leave the pane's volume behind, so
   * the target's OWNER decides where we land, not the pane's current volume id.
   * Skipping that re-resolution is what once stranded a pane: an SMB share
   * unmounted, the walk-up climbed from `/Volumes/<share>/sub` out to `/Volumes`
   * (which belongs to the ROOT volume), and listing it under the share's now-
   * unregistered id failed with "Volume not found" — permanently, since the poll
   * that triggered the walk-up sees the landed path exist and stops retrying.
   */
  function navigateToFallback(validPath: string | null) {
    const target = validPath ?? '~'
    // `~` and `/` are the walk-up's last-resort rungs: reaching one means the
    // pane's own volume root was unreachable. They're also not resolvable as-is
    // (`~` is expanded backend-side), so they route to the root volume directly.
    if (target === '~' || target === '/') {
      if (deps.getVolumeId() !== 'root' && deps.onVolumeChange) {
        log.info('Volume root unreachable, switching to root volume with path: {target}', { target })
        // `null` is a person leaving a volume that stopped answering; a walk-up answers a rung.
        const fellOffVolume = validPath !== null
        deps.onVolumeChange({ volumeId: 'root', volumePath: '/', targetPath: target, exact: true, fellOffVolume })
      } else {
        landOnFallback(target)
      }
      return
    }
    void ownerOf(target).then((volume) => {
      // An unresolvable owner (dead mount, statfs timeout) means we don't know
      // better than the pane's own volume, so land in place as before.
      if (volume && volume.id !== deps.getVolumeId() && deps.onVolumeChange) {
        log.info('Switching to volume {volumeId}, which owns the fallback path {target}', {
          target,
          volumeId: volume.id,
        })
        // `exact`: the walk's answer IS the landing. A root target would otherwise trade
        // itself for the volume's remembered folder, which may be the deleted one (#1341).
        deps.onVolumeChange({ volumeId: volume.id, volumePath: volume.path, targetPath: target, exact: true })
        return
      }
      landOnFallback(target)
    })
  }

  /** Which volume holds `target`, or `null` when nothing says. */
  async function ownerOf(target: string) {
    try {
      return (await resolvePathVolume(target)).volume
    } catch (error) {
      log.warn('Asking which volume holds the fallback path {target} broke down: {error}', { target, error })
      return null
    }
  }

  function landOnFallback(target: string) {
    deps.setCurrentPath(target)
    load(target)
  }

  return { navigateToFallback, landOnFallback }
}
