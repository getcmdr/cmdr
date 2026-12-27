/**
 * Live per-pane disk space: the reactive `volumeSpace` readout, the fetch, the
 * backend live-update listener, and the watch registration keyed by pane id.
 *
 * ❗ **Keyed by the disk under the pane's folder.** That's the volume the pane is
 * ON (`getSpaceVolume`, the pane's `paneVolumeOf` answer) unless the folder sits
 * below another mount inside it (a folder mount of `D:` on `C:`, a share's second
 * mount reached on the boot disk, a Linux `/home` partition): the backend's watch
 * answers that mount's key and root (`space_poller/disk_key.rs`, #1392), and the
 * readout follows it. A figure for the wrong disk is worse than none.
 *
 * It follows the volume by ANY route: a switcher pick, a walk-up after an eject,
 * a navigation into another drive. When the volume changes, the readout clears at
 * once, the watch moves, and a fresh answer is fetched; an answer for a volume or
 * disk the pane has since left is dropped. Driving it from the volume switch alone
 * left a pane that an eject walked to the boot disk showing the share's "232 GB of
 * 328 GB free" on every folder after (QA round 5, R4-1). A folder change within the
 * volume re-asks the watch (one in-memory mount-table read) and touches the readout
 * only when the disk changed.
 *
 * Disk images (`.dmg`) and views with no volume (the Servers list, search results)
 * show nothing and watch nothing. Two panes on the same disk register
 * independently (keyed by pane id), so one navigating away doesn't unwatch the
 * other; the backend polls each disk once for both.
 */

import {
  getVolumeSpace,
  watchVolumeSpace,
  unwatchVolumeSpace,
  onVolumeSpaceChanged,
  type SpaceInfo,
  type UnlistenFn,
} from '#lib/tauri-commands/index.js'
import { getAppLogger } from '#lib/logging/logger.js'
import { untrack } from 'svelte'

const log = getAppLogger('fileExplorer')

/** The volume a pane's space is read for: what `paneVolumeOf` answered, plus the pane's folder. */
export interface SpaceVolume {
  id: string
  path: string
  /** The pane's folder: below a mount inside the volume, that mount's disk is the one shown. */
  folder: string
  /** Disk images report no meaningful space. */
  isDiskImage: boolean
  /**
   * Whether the volume answers right now: a local one always, a session-backed one
   * while its session is live. ❗ Part of the key: a saved share and the live share it
   * becomes are one id at one path, and only this says the space is there to read.
   */
  isLive: boolean
}

export interface VolumeSpaceDeps {
  paneId: 'left' | 'right'
  /** The volume the pane is on (reactive read), or `null` for a view with none. */
  getSpaceVolume: () => SpaceVolume | null
}

export interface VolumeSpace {
  /** Live space for the disk under the pane's folder, or null (disk image / not yet fetched / no volume). */
  readonly volumeSpace: SpaceInfo | null
  /** Fetch space again for the disk the pane is on (after an operation changed it). */
  refresh: () => Promise<void>
  /** Register for live backend disk-space events. Call once from `onMount`. */
  startListening: () => void
  /** Drop the live-event listener and the watch. Call from `onDestroy`. */
  cleanup: () => void
}

function sameVolume(a: SpaceVolume | null, b: SpaceVolume | null): boolean {
  return a?.id === b?.id && a?.path === b?.path && a?.isDiskImage === b?.isDiskImage && a?.isLive === b?.isLive
}

function readable(volume: SpaceVolume | null): volume is SpaceVolume {
  return volume !== null && !volume.isDiskImage && volume.isLive
}

export function createVolumeSpace(deps: VolumeSpaceDeps): VolumeSpace {
  let volumeSpace = $state<SpaceInfo | null>(null)
  let unlistenSpaceChanged: UnlistenFn | undefined
  /** The volume the readout is for. Plain: the effect below is what moves it. */
  let current: SpaceVolume | null = null
  /** The disk the readout is for: the key `volume-space-changed` carries, and the path to ask. */
  let disk: { key: string; root: string } | null = null
  /** Bumped on every disk change, so an answer for a disk the pane left is dropped. */
  let generation = 0
  /** Bumped on every watch, so only the latest folder's answer moves the disk. */
  let watchSeq = 0

  function moveTo(next: { key: string; root: string } | null): void {
    disk = next
    generation++
    volumeSpace = null
  }

  async function refresh(): Promise<void> {
    const asked = generation
    if (!readable(current) || disk === null) {
      volumeSpace = null
      return
    }
    // ❗ Asked by the DISK's own root (the volume's, or the inner mount's), ❌ never the
    // pane's folder: the folder can be dead (an ejected share's mount point, the moment
    // the pane resolves to the boot disk and before it walks off) or not a filesystem
    // path at all (inside an archive). One fetch for a dead path left the readout blank
    // on every folder after.
    const shown = volumeSpace
    let answer: SpaceInfo | null
    try {
      answer = (await getVolumeSpace(disk.root)).data
    } catch (error) {
      // Nothing beats a stale figure here, unless the poller brought a fresh one meanwhile.
      log.warn('Asking for the free space of {disk} broke down: {error}', { disk: disk.key, error })
      if (asked === generation && volumeSpace === shown) volumeSpace = null
      return
    }
    // ❗ `null` is "this route can't tell", ❌ never "no space": a remote volume's path
    // (`sftp://`, `webdav://`) isn't in the mount table, so its figure comes only from the
    // poller, and a slow `null` here must not blank one that already arrived. A disk
    // change clears the readout in `moveTo`, so a stale figure can't survive this.
    if (asked === generation && answer !== null) volumeSpace = answer
  }

  /** Tell the backend which folder the pane shows; its answer names the disk under it. */
  async function watchFolder(volume: SpaceVolume): Promise<void> {
    const seq = ++watchSeq
    const watch = await watchVolumeSpace(deps.paneId, volume.id, volume.path, volume.folder)
    if (seq !== watchSeq || !sameVolume(current, volume)) return
    if (watch.key === disk?.key) return
    moveTo(watch)
    void refresh()
  }

  let watchedFolder: string | null = null
  $effect(() => {
    const volume = deps.getSpaceVolume()
    if (!sameVolume(volume, current)) {
      current = volume
      watchedFolder = null
      // The volume's own disk until the watch says the folder is on another.
      moveTo(volume ? { key: volume.id, root: volume.path } : null)
      untrack(() => {
        void unwatchVolumeSpace(deps.paneId)
        if (readable(volume)) void refresh()
      })
    }
    if (!readable(volume) || volume.folder === watchedFolder) return
    watchedFolder = volume.folder
    untrack(() => void watchFolder(volume))
  })

  function startListening(): void {
    // Live disk-space updates from the backend poller (typed event), for the disk
    // under the pane's folder and no other.
    void onVolumeSpaceChanged((payload) => {
      if (readable(current) && disk !== null && payload.key === disk.key) {
        volumeSpace = payload.space
      }
    }).then((fn) => {
      unlistenSpaceChanged = fn
    })
  }

  return {
    get volumeSpace() {
      return volumeSpace
    },
    refresh,
    startListening,
    cleanup: () => {
      unlistenSpaceChanged?.()
      void unwatchVolumeSpace(deps.paneId)
    },
  }
}
