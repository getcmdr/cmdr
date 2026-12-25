/**
 * The offer a switched-off share makes when someone opens it: direct connections back on, for
 * whichever switch is off.
 */

import { allowSmbDirectConnection, setDirectSmbConnection } from '#lib/tauri-commands/index.js'
import { getSetting, setSetting } from '#lib/settings/index.js'

const DIRECT_SMB_SETTING_KEY = 'network.directSmbConnection'

/**
 * Lets `share` on `server` connect directly again: its own switch, and "Connect directly to SMB
 * shares" when that's off too.
 *
 * ❗ Both, since either alone keeps the share shut. The setting is pushed here as well as by the
 * settings applier, and waited for, so the open that follows never reads the old value.
 */
export async function allowDirectConnection({ server, share }: { server: string; share: string }): Promise<void> {
  await allowSmbDirectConnection(server, share)
  if (getSetting(DIRECT_SMB_SETTING_KEY)) return
  setSetting(DIRECT_SMB_SETTING_KEY, true)
  await setDirectSmbConnection(true)
}
