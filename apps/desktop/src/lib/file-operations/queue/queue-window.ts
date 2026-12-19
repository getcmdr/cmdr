/**
 * Operation-queue window management.
 *
 * A real macOS vibrancy window (a sibling of Settings / Keyboard shortcuts, NOT a modal): it
 * lists every running and queued copy, move, delete, and trash operation with per-row
 * pause/resume/cancel, multi-select + "Cancel selected", and global pause/resume. It's a hard
 * window so the user can keep working in the main window while operations run in the background
 * and still manage them.
 *
 * The mechanics (open-or-raise, positioning, material, overlay title bar) are the shared
 * `#lib/utility-panel-window` opener's; the queue window's own capability file
 * (`capabilities/queue.json`) grants only what its page calls.
 */

import { getAppLogger } from '#lib/logging/logger.js'
import { tString } from '#lib/intl/messages.svelte.js'
import { openUtilityPanelWindow } from '#lib/utility-panel-window.js'

const log = getAppLogger('queue')

/** Base (scale = 1) window size. Roomy enough for several operation rows with
 *  inline progress bars; resizable, with the list scrolling inside.
 *
 *  The minimum is set by one row's contents, not by taste: a row's readout
 *  columns (bar label, amount, percent, rate, time left) are fixed-width, and
 *  below this the progress bars they sit beside squeeze down to nothing. Shrink
 *  the minimum only alongside `TransferProgressReadout`'s compact columns.
 *
 *  Both numbers carry 80 px for the "Bytes" / "Files" label column in front of
 *  each bar. That column is `auto`, so it costs whatever the locale's longer
 *  word measures plus one 4 px gap: 36 px in English, 70 px in Dutch
 *  ("Onderdelen", the widest of the ten locales), 71 px in the `en-XA`
 *  pseudo-locale (measured in the queue webview at `--font-size-sm`; macOS
 *  15.5, 2026-08-09). 80 px covers the worst of those with room to spare.
 *
 *  On top of the readout's floor, the minimum leaves the summary line room to
 *  say what a row acts on and where ("Copying 2 folders and 1 file Dropbox →
 *  cmdr-s3-test/…/folder"), and the initial width shows a typical destination
 *  whole.
 *
 *  The height fits one running transfer with its six-row live tree (about 245 px
 *  with its readout) under the header (the title-bar line plus the toolbar), and
 *  still shows five or so waiting rows below it, so the line behind the work
 *  stays in view (measured in a dev build at the default text size, 2026-10-12). */
const BASE_WIDTH = 960
const BASE_HEIGHT = 560
const MIN_WIDTH = 744
const MIN_HEIGHT = 280

/**
 * Opens the operation-queue window, or raises it if already open (singleton, like Settings).
 * `queue` isn't a debug category, so both paths log at info.
 */
export async function openQueueWindow(): Promise<void> {
  await openUtilityPanelWindow({
    label: 'queue',
    url: '/queue',
    title: tString('queue.windowTitle'),
    baseSize: { width: BASE_WIDTH, height: BASE_HEIGHT },
    minSize: { width: MIN_WIDTH, height: MIN_HEIGHT },
    log,
  })
}
