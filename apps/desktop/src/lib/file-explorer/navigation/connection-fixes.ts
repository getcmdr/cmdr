/**
 * What puts a server's or share's connection right, by volume: sign in again, try again now, and
 * look at a changed key. The ONE body behind each button, whichever surface it was pressed on: the
 * pane's connect views (`../pane/connect/smb-view-state.svelte.ts`), the drive status menu, the
 * switcher's submenu, and the palette (`row-menu.ts::runRowFix`).
 */

import { disconnectPlace } from '#lib/tauri-commands/index.js'
import { connectPlace, type ConnectedPlace } from '#lib/servers/connect-flow.js'
import { openSignInForPlace } from '#lib/servers/open-sign-in.js'
import { getAppLogger } from '#lib/logging/logger.js'
import { smbReconnectManager } from '../network/smb-reconnect-manager.svelte'
import type { VolumeChangePayload } from '../pane/types'

const log = getAppLogger('fileExplorer')

/** The pane standing on the volume, for a fix that has to put it somewhere. */
export interface PaneOnVolume {
  /** The volume the pane is on right now, read live: a sheet can stay open for minutes. */
  getVolumeId: () => string
  getVolumePath: () => string
  getCurrentPath: () => string
  /** Enters a volume the way a switcher pick does. */
  enter: (change: VolumeChangePayload) => void
}

/**
 * Signs in to a volume that stopped for a missing credential, through `connectPlace`'s arm 2.
 *
 * ❗ Through the FLOW rather than straight to the sheet, so the one place that picks a move by a
 * volume's standing keeps picking it: arm 2 is what supplies `registered: true` (a volume is filed
 * under this id, so the sheet MENDS it with `reconnectVolumeWithCredentials` rather than dialing,
 * which would register a second volume under a second id) AND the `needs_credentials` reason the
 * sheet's first round says out loud.
 */
export async function signInToVolume(volumeId: string, pane?: PaneOnVolume): Promise<void> {
  const result = await connectPlace({ volumeId, connectionState: 'needs_sign_in', openSignIn: openSignInForPlace })
  // Another account added from the sheet is another place. A sign-in that worked needs nothing here:
  // the volume reports it. ❗ Only while the pane still stands where the sheet was opened.
  if (result.kind !== 'connected_elsewhere' || pane?.getVolumeId() !== volumeId) return
  enterPlace(pane, result.place)
}

/**
 * Tries a dropped connection again now: skips a running cycle's wait, restarts one that gave up, or
 * starts one where no pane was watching.
 */
export function retryConnection(volumeId: string): void {
  if (smbReconnectManager.isActive(volumeId)) {
    smbReconnectManager.retryNow(volumeId)
    return
  }
  void connectPlace({ volumeId, connectionState: 'disconnected' })
}

/**
 * "Check the key": the two manual steps (Disconnect, then open the place again) as one, ending on
 * the sheet's key step.
 *
 * ❗ The backend keeps no pending prompt for a REGISTERED volume, so this drops the dead session
 * first, and only then dials the saved place through `connectPlace`'s arm 3: that dial's
 * `needs_host_key_approval` carries the key the server presents NOW, and the sheet shows it with
 * its own choices. ❌ It trusts nothing itself. The dial stops at the host key, before any secret is
 * offered, and dialing while the volume is still registered would answer `already_connected`
 * instead of a prompt.
 *
 * Dropping the session sends a pane on it home (`volume-unmounted`), so a sheet that connects puts
 * it back where it was; a cancelled one leaves it home, the same place Disconnect does.
 */
export async function checkHostKey(volumeId: string, pane?: PaneOnVolume): Promise<void> {
  const back = pane && { volumeId, volumePath: pane.getVolumePath(), targetPath: pane.getCurrentPath() }
  smbReconnectManager.cancel(volumeId)
  try {
    await disconnectPlace(volumeId)
  } catch (e) {
    log.warn('Disconnecting the place {volumeId} broke down: {error}', { volumeId, error: e })
  }
  const result = await connectPlace({ volumeId, connectionState: 'saved', openSignIn: openSignInForPlace })
  if (!pane) return
  if (back && (result.kind === 'connected' || result.kind === 'already_live')) {
    pane.enter(back)
  } else if (result.kind === 'connected_elsewhere') {
    enterPlace(pane, result.place)
  }
}

function enterPlace(pane: PaneOnVolume, { volumeId, root }: ConnectedPlace): void {
  pane.enter({ volumeId, volumePath: root, targetPath: root })
}
