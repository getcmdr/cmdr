import { resolvePathVolume } from '#lib/tauri-commands/index.js'
import { getAppLogger } from '#lib/logging/logger.js'
import { tString } from '#lib/intl/messages.svelte.js'
import { addToast } from '#lib/ui/toast/index.js'
import type { VolumeInfo } from '#lib/file-explorer/types.js'
import { openFileViewer } from './open-viewer'

const log = getAppLogger('viewer')

/**
 * Opens the viewer for a path that arrived without its volume: an MCP
 * `dialog open file-viewer` call names only a path.
 *
 * ❗ Asks the backend which volume holds the path, ❌ never assumes `root`: the
 * viewer opens a phone's or server's file against the volume it's given, and
 * against `root` it answers `notFound`. Resolving never dials (a phone answers
 * from its cached device row, a server from its saved row), and a path nothing
 * claims opens on the local drive. When asking breaks down, a toast says so and no viewer opens.
 */
export async function openFileViewerForPath(filePath: string): Promise<void> {
  let volume: VolumeInfo | null
  try {
    volume = (await resolvePathVolume(filePath)).volume
  } catch (error) {
    log.warn('Asking which volume holds a file to view broke down: {error}', { error })
    addToast(tString('fileExplorer.navigation.locationUnreachableToast'), { level: 'info' })
    return
  }
  await openFileViewer(filePath, volume?.id ?? 'root')
}
