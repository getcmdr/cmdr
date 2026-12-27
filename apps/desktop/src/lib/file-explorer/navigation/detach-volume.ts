import { ejectAllOnDisk, ejectVolume } from '#lib/tauri-commands/index.js'
import { isVolumeBusy, isVolumeEjecting } from '#lib/stores/volume-busy-store.svelte.js'
import { addToast } from '#lib/ui/toast/index.js'
import { nextStepToast } from '#lib/ui/toast/next-step-toast.js'
import { tString } from '#lib/intl/messages.svelte.js'
import { asEjectError } from './eject-error'
import { wordEjectRefusal } from './eject-error-messages'
import { raiseEjectRefusal, retireEjectRefusal } from './eject-refusal-toast'
import { disconnectServerPlace } from './server-row-actions'
import { detachSubjectOf, type DetachAction } from './detach-control'
import type { VolumeInfo } from '../types'

/**
 * Runs the action `detachControlFor` chose for this volume.
 *
 * ❗ Both surfaces go through here, so the button that says Disconnect can't send an
 * eject: the words and the action come from one answer and are spent in one place.
 */
export async function runDetach(volume: VolumeInfo, action: DetachAction): Promise<void> {
  if (action === 'disconnect-place') {
    if (isVolumeBusy(volume.id)) return
    await disconnectServerPlace(volume.id, volume.name)
    return
  }
  await detachVolume(volume)
}

/**
 * Press the eject-or-disconnect control: the chip's and every switcher row's run this.
 *
 * ❗ It guards again on its own. The controls render disabled while a transfer touches the
 * volume or its eject is still running, but a keyboard or edge path could still reach here:
 * don't tear down a volume mid-transfer, and don't ask twice (the backend would only join
 * the eject already running).
 *
 * Success mostly says nothing: the volume leaves the list on its own through `volume-unmounted` /
 * `mtp-device-disconnected`, which is the feedback. A refusal speaks the catalog through
 * `wordEjectRefusal`, ❌ never `diskutil`'s stderr.
 */
export async function detachVolume(volume: VolumeInfo): Promise<void> {
  if (isVolumeBusy(volume.id) || isVolumeEjecting(volume.id)) return
  await ejectAndSay({ volumeId: volume.id, volumeName: volume.name, shownRoot: volume.path })
}

/** The volume menu's "Eject all", with the same guards as {@link detachVolume}. */
export async function detachAllOnDisk(volume: VolumeInfo): Promise<void> {
  if (isVolumeBusy(volume.id) || isVolumeEjecting(volume.id)) return
  await ejectAllAndSay(volume.id)
}

/**
 * Ejects one volume and says what the person needs to hear. A drive that stays attached is the one
 * success with words: the row leaving the list would otherwise read as "safe to unplug".
 *
 * `shownRoot` is the root the pressed control showed. A Windows share can sit on two drive letters under one
 * volume ID, and the eject takes the one the person saw.
 */
export async function ejectAndSay({
  volumeId,
  volumeName,
  shownRoot,
}: {
  volumeId: string
  volumeName: string
  shownRoot: string | null
}): Promise<void> {
  try {
    const outcome = await ejectVolume(volumeId, shownRoot)
    retireEjectRefusal(volumeId)
    if (outcome === 'volumeEjectedDiskStays') {
      addToast(tString('fileExplorer.pane.ejectedDriveStaysToast', { volumeName }), {
        level: 'info',
        ...nextStepToast(`drive-stays:${volumeId}`),
      })
    }
  } catch (e) {
    // A share's toast says its OS's verb ("Couldn't unmount media: …"), as its control did.
    const key =
      detachSubjectOf({ id: volumeId }) === 'share'
        ? 'fileExplorer.pane.detachShareFailedToast'
        : 'fileExplorer.pane.ejectFailedToast'
    raiseEjectRefusal(volumeId, tString(key, { volumeName, message: wordEjectRefusal(e) }), e)
  }
}

/**
 * Ejects every volume on the disk, saying whether a refusal left the drive exactly as it was.
 * Success says nothing, since every row leaves the list.
 */
export async function ejectAllAndSay(volumeId: string): Promise<void> {
  try {
    await ejectAllOnDisk(volumeId)
    retireEjectRefusal(volumeId)
  } catch (e) {
    const key =
      asEjectError(e)?.type === 'heldBeforeEject'
        ? 'fileExplorer.pane.ejectAllHeldToast'
        : 'fileExplorer.pane.ejectAllFailedToast'
    raiseEjectRefusal(volumeId, tString(key, { message: wordEjectRefusal(e) }), e)
  }
}
