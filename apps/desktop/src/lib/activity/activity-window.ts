/**
 * The AI activity window's opener: a singleton glass utility window, a sibling of the operation
 * queue (`#lib/file-operations/queue/queue-window`), and opened by the same shared
 * `#lib/utility-panel-window` mechanics.
 *
 * It runs on the MAIN window, which holds the window-creation and monitor perms
 * (`docs/guides/adding-a-window.md`); the activity window's own capability file
 * (`capabilities/activity.json`) grants only what its page calls. Every opener in the app (the
 * rail, the status corner, the View menu, the palette) reaches the main window's copy of this
 * function.
 */

import { getAppLogger } from '#lib/logging/logger.js'
import { tString } from '#lib/intl/messages.svelte.js'
import { openUtilityPanelWindow } from '#lib/utility-panel-window.js'

const log = getAppLogger('activity')

export const ACTIVITY_WINDOW_LABEL = 'activity'

/** Base (scale = 1) size. Wide on purpose: a row carries a title, who did it, a status tag, and
 *  a full path or the model's reason under it, and the card chose a window over the rail for
 *  exactly that room. The minimum still fits the filter chips on two lines. */
const BASE_WIDTH = 880
const BASE_HEIGHT = 600
const MIN_WIDTH = 560
const MIN_HEIGHT = 320

/** Opens the AI activity window, or raises it if it's already open. */
export async function openActivityWindow(): Promise<void> {
  await openUtilityPanelWindow({
    label: ACTIVITY_WINDOW_LABEL,
    url: '/activity',
    title: tString('activity.windowTitle'),
    baseSize: { width: BASE_WIDTH, height: BASE_HEIGHT },
    minSize: { width: MIN_WIDTH, height: MIN_HEIGHT },
    log,
  })
}
