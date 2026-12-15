/**
 * The short "{file} is opening in {app}…" toast Enter and double-click raise when a
 * file goes to its default app.
 *
 * The launch itself is fire-and-forget (`open`), so without this a file on a slow
 * share looks like a dead keypress for seconds. The app name comes from LaunchServices
 * by EXTENSION (`default_app_name`), which never touches the file, so the toast lands
 * as fast on a slow share as on a local disk. A bundle (`.app`) skips the lookup: it
 * IS the app.
 *
 * Never throws and never delays the launch: the caller starts both side by side.
 *
 * With Cmdr's open-with rules, the backend's name lookup answers the rule's app first,
 * so a ruled `.flac` reads "opening in foobar2000…". An open that skips the rules passes
 * `ignoreRules`, and the lookup names the OS's own pick, the app that open lands in.
 */

import { defaultAppName } from '#lib/tauri-commands/index.js'
import { addToast } from '#lib/ui/toast/index.js'
import { tString } from '#lib/intl/messages.svelte.js'
import type { FileEntry } from '../../types'

/** What opening a file reads of its row: a pane's `FileEntry`, or any list's file (an AI suggestion's). */
export type OpenableEntry = Pick<FileEntry, 'path' | 'name' | 'isDirectory'>

/** How long the toast stays. Long enough to read, short enough to never pile up. */
export const OPENING_TOAST_MS = 2000

/**
 * One id, so a burst of Enter presses replaces the toast instead of stacking it, and
 * an open that didn't happen replaces it with the reason (`default-app-open.ts`).
 */
export const OPENING_TOAST_ID = 'opening-file'

/** Whether the open skips Cmdr's rules, so the toast names the OS's pick, not a rule's app. */
export interface AnnounceOptions {
  ignoreRules?: boolean
}

export async function announceOpening(entry: OpenableEntry, options: AnnounceOptions = {}): Promise<void> {
  const ignoreRules = options.ignoreRules === true
  // `defaultAppName` answers `null` rather than throwing (off macOS, or no app).
  const appName = entry.isDirectory ? null : await defaultAppName(entry.path, { ignoreRules })
  const message = appName
    ? tString('fileExplorer.openingToast.withApp', { fileName: entry.name, appName })
    : tString('fileExplorer.openingToast.noApp', { fileName: entry.name })
  addToast(message, { id: OPENING_TOAST_ID, dismissal: 'transient', timeoutMs: OPENING_TOAST_MS })
}

/**
 * The "Opening {fileName}…" toast for an `.exe` Enter is still probing for a self-extracting
 * archive: the same wording and id as the launch's own toast, so the launch (or the browse
 * that dismisses it) replaces it. Names no app, since it isn't known yet whether this opens one.
 */
export function announceProbing(entry: OpenableEntry): void {
  addToast(tString('fileExplorer.openingToast.noApp', { fileName: entry.name }), {
    id: OPENING_TOAST_ID,
    dismissal: 'transient',
    timeoutMs: OPENING_TOAST_MS,
  })
}
