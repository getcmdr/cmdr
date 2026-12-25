/**
 * The open panel for an SSH key file, for the add form's Advanced field and the sign-in
 * sheet's "Choose a key file…".
 */

// eslint-disable-next-line no-restricted-imports -- OS-only: the SFTP key file the backend reads off this disk. It stays native (`C:\\…\\id_ed25519` on Windows), the same text a person types into the field.
import { open as openFilePicker } from '@tauri-apps/plugin-dialog'
import { noticeIfPickerRefused } from '#lib/updates/picker-refused.js'
import { getHomeFolder } from '#lib/tauri-commands/index.js'
import { getAppLogger } from '#lib/logging/logger.js'

const log = getAppLogger('servers')

/**
 * Asks for a key file, or `null` when nothing was picked.
 *
 * ❗ Opens on `~/.ssh`, where the keys are: it's a hidden folder, so nobody could browse
 * there from anywhere else.
 */
export async function pickKeyFile(): Promise<string | null> {
  try {
    const picked = await openFilePicker({ multiple: false, directory: false, defaultPath: await sshFolder() })
    if (typeof picked === 'string') return picked
    await noticeIfPickerRefused()
  } catch (e) {
    // The panel not opening leaves everything as it was. Nothing to put on screen.
    log.warn('The key-file picker did not open: {error}', { error: e })
  }
  return null
}

async function sshFolder(): Promise<string | undefined> {
  try {
    const home = await getHomeFolder()
    return home === '' ? undefined : `${home}/.ssh`
  } catch {
    return undefined
  }
}
