/** The way from the once-ever notice to the "Open all selected files" row in Settings. */

import { openSettingsWindow, settingAnchorId } from '#lib/settings/settings-window.js'
import { getAppLogger } from '#lib/logging/logger.js'

const log = getAppLogger('fileExplorer')

/**
 * Opens Settings > Behavior > Opening files at the row. Swallows a failure into a log line: a
 * window that won't open is not worth throwing out of a toast button.
 */
export async function openSettingsToEnterOpensSelection(): Promise<void> {
  try {
    await openSettingsWindow(
      'enter-opens-selection-toast',
      ['Behavior', 'Opening files'],
      settingAnchorId('behavior.enterOpensSelection'),
    )
  } catch (error) {
    log.warn('Failed to open Settings from the Enter notice: {error}', { error })
  }
}
