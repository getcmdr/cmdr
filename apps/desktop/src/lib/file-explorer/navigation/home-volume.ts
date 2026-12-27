import { DEFAULT_VOLUME_ID, getDefaultVolumeId } from '#lib/tauri-commands/index.js'
import { getAppLogger } from '#lib/logging/logger.js'

const log = getAppLogger('fileExplorer')

/**
 * The volume a pane goes to when its own is gone, or at startup.
 *
 * ❗ Never rejects: the pane has to land somewhere it works, and the backend always registers
 * its default volume as `DEFAULT_VOLUME_ID`, so that id is right even when asking broke down.
 */
export async function homeVolumeId(): Promise<string> {
  try {
    return await getDefaultVolumeId()
  } catch (error) {
    log.warn('Asking for the default volume broke down, so panes use the main one: {error}', { error })
    return DEFAULT_VOLUME_ID
  }
}
